use crate::coords::PageGeometry;
use crate::pdfium_ffi::{with_pdfium, OwnedDoc};
use crate::render::render_page_bgra;
use crate::types::{
    FitMode, MergeInput, NormRect, OrganizeStep, PageNumberConfig, WatermarkConfig,
};
use crate::DocumentManager;

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn test_coords_rotations_and_nonzero_cropbox() {
    for rot in 0..4 {
        let g = PageGeometry {
            media_box: [0.0, 0.0, 600.0, 800.0],
            crop_box: [50.0, 100.0, 550.0, 700.0], // 500x600
            rotation: rot,
        };
        let rect = NormRect {
            x: 0.2,
            y: 0.3,
            w: 0.4,
            h: 0.25,
        };
        let pdf_box = g.norm_ui_rect_to_pdf(rect);
        let back = g.pdf_rect_to_norm_ui(pdf_box);
        assert!(approx_eq(rect.x, back.x), "rot={} x mismatch", rot);
        assert!(approx_eq(rect.y, back.y), "rot={} y mismatch", rot);
        assert!(approx_eq(rect.w, back.w), "rot={} w mismatch", rot);
        assert!(approx_eq(rect.h, back.h), "rot={} h mismatch", rot);
    }
}

#[test]
fn test_real_vietnamese_unicode_text_add_and_replace_no_whiteout() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("create blank");

    let old_phrase = "OLD_TEXT_TO_DELETE_999";
    mgr.add_text_object(
        &info.doc_id,
        0,
        old_phrase,
        0.1,
        0.15,
        "Arial",
        false,
        false,
        16.0,
        [0, 0, 0, 255],
    )
    .expect("add text");

    let txt1 = mgr.extract_page_text(&info.doc_id, 0).expect("extract 1");
    assert!(txt1.contains(old_phrase));

    let objs = mgr.list_page_objects(&info.doc_id, 0).expect("list objs");
    let text_obj = objs.iter().find(|o| o.obj_type == "text").expect("text obj");

    let vn_phrase = "Cộng hòa Xã hội Chủ nghĩa Việt Nam — Đặng Ắ Ằ Ố Ứ";
    mgr.replace_text_object(
        &info.doc_id,
        0,
        text_obj.index,
        vn_phrase,
        "Arial",
        true,
        false,
        18.0,
        [20, 40, 120, 255],
    )
    .expect("replace text");

    let txt2 = mgr.extract_page_text(&info.doc_id, 0).expect("extract 2");
    assert!(!txt2.contains(old_phrase), "Old text MUST be completely gone, not covered!");
    assert!(txt2.contains("Cộng hòa Xã hội"), "Vietnamese text must round-trip: {}", txt2);

    // Undo restores old text, Redo restores Vietnamese text
    mgr.undo(&info.doc_id).expect("undo");
    let txt_undo = mgr.extract_page_text(&info.doc_id, 0).expect("extract undo");
    assert!(txt_undo.contains(old_phrase));

    mgr.redo(&info.doc_id).expect("redo");
    let txt_redo = mgr.extract_page_text(&info.doc_id, 0).expect("extract redo");
    assert!(txt_redo.contains("Cộng hòa Xã hội"));
}

#[test]
fn test_real_object_move_and_delete() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(600.0, 800.0).expect("blank");

    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.2,
            h: 0.15,
        },
        [220, 30, 30, 255],
        [0, 0, 0, 255],
        2.0,
    )
    .expect("insert rect");

    let objs1 = mgr.list_page_objects(&info.doc_id, 0).expect("list 1");
    assert_eq!(objs1.len(), 1);
    let orig_x = objs1[0].norm_rect.x;

    mgr.transform_object(&info.doc_id, 0, 0, 0.25, 0.2, 1.0, 1.0, 0.0)
        .expect("move rect");
    let objs2 = mgr.list_page_objects(&info.doc_id, 0).expect("list 2");
    assert!(objs2[0].norm_rect.x > orig_x + 0.20);

    mgr.delete_object(&info.doc_id, 0, 0).expect("delete rect");
    let objs3 = mgr.list_page_objects(&info.doc_id, 0).expect("list 3");
    assert_eq!(objs3.len(), 0);
}

#[test]
fn test_crop_and_split_a3_to_2xa4_pixel_verification() {
    let mgr = DocumentManager::new();
    // A3 Landscape: 1190.55 x 841.89 pt
    let info = mgr.create_blank_pdf(1190.55, 841.89).expect("blank A3");

    // Paint left half RED, right half BLUE
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        },
        [240, 20, 20, 255],
        [240, 20, 20, 0],
        0.0,
    )
    .expect("left red");
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.5,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        },
        [20, 40, 240, 255],
        [20, 40, 240, 0],
        0.0,
    )
    .expect("right blue");

    // Split 2x1 -> 2 A4 portrait pages
    let split_info = mgr
        .split_page_grid(&info.doc_id, &[0], 2, 1)
        .expect("split A3");
    assert_eq!(split_info.page_count, 2);
    assert!((split_info.pages[0].width_pt - 595.275).abs() < 1.0);
    assert!((split_info.pages[1].width_pt - 595.275).abs() < 1.0);

    let bytes = mgr.get_raw_bytes(&info.doc_id).expect("bytes");
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes, None)?;
        let (w0, h0, b0) = render_page_bgra(api, &doc, 0, 0.25, 512)?;
        let idx0 = (((h0 / 2) * w0 + (w0 / 2)) * 4) as usize;
        // BGRA: B=b0[idx0], G=b0[idx0+1], R=b0[idx0+2]
        assert!(b0[idx0 + 2] > 200 && b0[idx0] < 50, "Page 0 center must be RED");

        let (w1, h1, b1) = render_page_bgra(api, &doc, 1, 0.25, 512)?;
        let idx1 = (((h1 / 2) * w1 + (w1 / 2)) * 4) as usize;
        assert!(b1[idx1] > 200 && b1[idx1 + 2] < 50, "Page 1 center must be BLUE");
        Ok(())
    })
    .expect("pixel verify");

    // Also verify CropBox reduces visible page dimensions
    let cropped = mgr
        .crop_pages(
            &info.doc_id,
            &[0],
            NormRect {
                x: 0.1,
                y: 0.1,
                w: 0.8,
                h: 0.8,
            },
        )
        .expect("crop");
    assert!((cropped.pages[0].width_pt - 595.275 * 0.8).abs() < 2.0);
}

#[test]
fn test_organize_imposition_nup_booklet_and_merge() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    // Organize: duplicate to 5 pages + 1 blank A3 = 6 pages
    let steps = vec![
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 1,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        },
        OrganizeStep::BlankPage {
            width_pt: 841.89,
            height_pt: 1190.55,
        },
    ];
    let org_info = mgr.organize_pages(&info.doc_id, &steps).expect("organize");
    assert_eq!(org_info.page_count, 6);

    // Resize page 5 to A4
    let res_info = mgr
        .resize_pages(&info.doc_id, &[5], 595.28, 841.89, FitMode::Fit)
        .expect("resize");
    assert!((res_info.pages[5].width_pt - 595.28).abs() < 1.0);

    // Page numbers & Watermark
    mgr.apply_page_numbers(
        &info.doc_id,
        &PageNumberConfig {
            pages: vec![0, 1, 2, 3, 4, 5],
            position: "bottom-center".into(),
            start_number: 1,
            format: "Trang {n}/{total}".into(),
            font_family: "Arial".into(),
            font_size: 10.0,
            color_rgba: [40, 40, 40, 255],
            margin_pt: 20.0,
        },
    )
    .expect("page numbers");
    mgr.apply_watermark(
        &info.doc_id,
        &WatermarkConfig {
            pages: vec![0, 1],
            text: "BẢN NHÁP NỘI BỘ".into(),
            font_family: "Arial".into(),
            font_size: 40.0,
            color_rgba: [200, 30, 30, 100],
            angle_deg: 45.0,
        },
    )
    .expect("watermark");

    let tmp_dir = std::env::temp_dir().join(format!("rustpdf_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // N-Up 2x2 -> 6 pages becomes 2 sheets
    let nup_path = tmp_dir.join("nup.pdf");
    mgr.build_nup_to_file(
        &info.doc_id,
        2,
        2,
        595.28,
        841.89,
        18.0,
        8.0,
        true,
        nup_path.to_str().unwrap(),
    )
    .expect("nup");
    let nup_doc = mgr.open_pdf(nup_path.to_str().unwrap(), None).expect("open nup");
    assert_eq!(nup_doc.page_count, 2);

    // Booklet: 6 pages -> padded to 8 -> 4 sides (2 sheets front+back)
    let bk_path = tmp_dir.join("booklet.pdf");
    mgr.build_booklet_to_file(
        &info.doc_id,
        841.89,
        595.28,
        12.0,
        true,
        false,
        bk_path.to_str().unwrap(),
    )
    .expect("booklet");
    let bk_doc = mgr.open_pdf(bk_path.to_str().unwrap(), None).expect("open booklet");
    assert_eq!(bk_doc.page_count, 4);

    // Merge vector + flatten
    let merged_path = tmp_dir.join("merged.pdf");
    mgr.merge_files_to_pdf(
        &[
            MergeInput::Pdf {
                path: nup_path.to_string_lossy().to_string(),
                password: None,
            },
            MergeInput::Pdf {
                path: bk_path.to_string_lossy().to_string(),
                password: None,
            },
        ],
        None,
        merged_path.to_str().unwrap(),
    )
    .expect("merge");
    let merged_doc = mgr
        .open_pdf(merged_path.to_str().unwrap(), None)
        .expect("open merged");
    assert_eq!(merged_doc.page_count, 6);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_rotated_text_page_numbers_watermark_and_object_resize() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    let steps = vec![
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 1,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 2,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 3,
        },
    ];
    let org = mgr.organize_pages(&info.doc_id, &steps).expect("4 rotated pages");
    assert_eq!(org.page_count, 4);

    for p_idx in 0..4 {
        mgr.add_text_object(
            &info.doc_id,
            p_idx,
            "Chữ đứng tiếng Việt 123",
            0.15,
            0.2,
            "Arial",
            false,
            false,
            14.0,
            [10, 10, 10, 255],
        )
        .expect("add upright text on rotated page");

        let extracted = mgr.extract_page_text(&info.doc_id, p_idx).expect("extract");
        assert!(
            extracted.contains("Chữ đứng tiếng Việt"),
            "page {} missing text: {}",
            p_idx,
            extracted
        );
    }

    let (recs, _) = mgr.smart_auto_rotate(&info.doc_id, false).expect("auto rotate check");
    for &(p_idx, delta) in &recs {
        assert_eq!(
            delta, 0,
            "upright text on rotated page {} should have delta 0, got {}",
            p_idx, delta
        );
    }

    // Intentionally rotate page 0 by 90° CW so its text becomes sideways, then verify smart_auto_rotate fixes it back
    mgr.rotate_pages(&info.doc_id, &[0], 1).expect("rotate p0 sideways");
    let (recs2, applied) = mgr.smart_auto_rotate(&info.doc_id, true).expect("smart auto rotate apply");
    assert_eq!(recs2[0].1, 3, "sideways page 0 should recommend delta 3 (90 CCW)");
    assert!(applied.is_some());
    let (recs3, _) = mgr.smart_auto_rotate(&info.doc_id, false).expect("after fix");
    assert_eq!(recs3[0].1, 0, "after smart auto rotate, delta should be 0");

    mgr.apply_page_numbers(
        &info.doc_id,
        &PageNumberConfig {
            pages: vec![0, 1, 2, 3],
            position: "bottom-right".into(),
            start_number: 1,
            format: "Trang {n}/{total}".into(),
            font_family: "Arial".into(),
            font_size: 10.0,
            color_rgba: [30, 30, 30, 255],
            margin_pt: 20.0,
        },
    )
    .expect("page numbers on rotated pages");

    mgr.apply_watermark(
        &info.doc_id,
        &WatermarkConfig {
            pages: vec![1],
            text: "XOAY 90".into(),
            font_family: "Arial".into(),
            font_size: 32.0,
            color_rgba: [217, 74, 39, 100],
            angle_deg: 30.0,
        },
    )
    .expect("watermark on rotated page");

    let objs_before = mgr.list_page_objects(&info.doc_id, 1).expect("list page 1");
    let rect_info = mgr
        .insert_rect_object(
            &info.doc_id,
            1,
            NormRect {
                x: 0.2,
                y: 0.2,
                w: 0.2,
                h: 0.1,
            },
            [200, 50, 50, 128],
            [0, 0, 0, 255],
            1.0,
        )
        .expect("insert rect on rotated page");
    assert_eq!(rect_info.page_count, 4);
    let rect_idx = objs_before.len();
    let objs_mid = mgr.list_page_objects(&info.doc_id, 1).expect("list mid");
    let w_before = objs_mid[rect_idx].norm_rect.w;
    let h_before = objs_mid[rect_idx].norm_rect.h;

    mgr.transform_object(&info.doc_id, 1, rect_idx, 0.0, 0.0, 2.0, 1.0, 0.0)
        .expect("scale x2 on rotated page");
    let objs_after = mgr.list_page_objects(&info.doc_id, 1).expect("list after");
    assert!(
        (objs_after[rect_idx].norm_rect.w - w_before * 2.0).abs() < 0.03,
        "expected width ~{}, got {}",
        w_before * 2.0,
        objs_after[rect_idx].norm_rect.w
    );
    assert!(
        (objs_after[rect_idx].norm_rect.h - h_before).abs() < 0.03,
        "expected height ~{}, got {}",
        h_before,
        objs_after[rect_idx].norm_rect.h
    );
}

#[test]
fn test_replace_text_multiline_empty_and_scaled_font_size() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    mgr.add_text_object(
        &info.doc_id,
        0,
        "Chữ ban đầu",
        0.1,
        0.15,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("add initial");

    mgr.replace_text_object(
        &info.doc_id,
        0,
        0,
        "Dòng một\nDòng hai",
        "Arial",
        false,
        false,
        14.0,
        [10, 20, 30, 255],
    )
    .expect("replace multiline");

    let objs = mgr.list_page_objects(&info.doc_id, 0).expect("list objs");
    let text_objs: Vec<_> = objs.iter().filter(|o| o.obj_type == "text").collect();
    assert_eq!(text_objs.len(), 2, "expected 2 text objects for 2 lines");

    let txt = mgr.extract_page_text(&info.doc_id, 0).expect("extract");
    assert!(!txt.contains("Chữ ban đầu"));
    assert!(txt.contains("Dòng một"));
    assert!(txt.contains("Dòng hai"));

    mgr.transform_object(&info.doc_id, 0, text_objs[0].index, 0.0, 0.0, 2.0, 2.0, 0.0)
        .expect("scale text 2x");
    let objs_scaled = mgr.list_page_objects(&info.doc_id, 0).expect("list scaled");
    let scaled_size = objs_scaled[text_objs[0].index].font_size.unwrap_or(0.0);
    assert!(
        (scaled_size - 28.0).abs() < 1.0,
        "expected effective scaled font_size ~28.0, got {}",
        scaled_size
    );

    mgr.replace_text_object(
        &info.doc_id,
        0,
        text_objs[0].index,
        "",
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("replace with empty deletes object");
    let objs_after_del = mgr.list_page_objects(&info.doc_id, 0).expect("list after del");
    assert_eq!(objs_after_del.len(), 1);
}

#[test]
fn test_generate_smoke_sample_if_requested() {
    let Ok(out_path) = std::env::var("RUSTPDF_SMOKE_SAMPLE_PATH") else {
        return;
    };
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    let steps = vec![
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        },
        OrganizeStep::BlankPage {
            width_pt: 1190.55,
            height_pt: 841.89,
        },
        OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 1,
        },
    ];
    mgr.organize_pages(&info.doc_id, &steps).expect("3 pages");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "RustPDF Smoke Sample — Tiếng Việt Unicode",
        0.1,
        0.12,
        "Arial",
        true,
        false,
        18.0,
        [27, 31, 39, 255],
    )
    .expect("p0 text");
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.1,
            y: 0.25,
            w: 0.35,
            h: 0.15,
        },
        [217, 74, 39, 60],
        [217, 74, 39, 255],
        2.0,
    )
    .expect("p0 rect");
    mgr.add_text_object(
        &info.doc_id,
        1,
        "A3 Trái",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        20.0,
        [0, 0, 0, 255],
    )
    .expect("p1 left");
    mgr.add_text_object(
        &info.doc_id,
        1,
        "A3 Phải",
        0.6,
        0.2,
        "Arial",
        false,
        false,
        20.0,
        [0, 0, 0, 255],
    )
    .expect("p1 right");
    mgr.add_text_object(
        &info.doc_id,
        2,
        "Trang xoay 90° — Chữ đứng",
        0.15,
        0.2,
        "Arial",
        false,
        false,
        16.0,
        [20, 60, 140, 255],
    )
    .expect("p2 rotated text");

    mgr.save_doc(&info.doc_id, Some(&out_path))
        .expect("save smoke sample");
}

#[test]
fn test_render_sharp_png_and_thumbnail_png() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Kiểm tra độ nét PNG",
        0.1,
        0.15,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("add text");
    let page_png = mgr.render_page_png(&info.doc_id, 0, 2.0).expect("page png");
    assert!(page_png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    let thumb_png = mgr.render_thumbnail_png(&info.doc_id, 0, 480).expect("thumb png");
    assert!(thumb_png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
}

#[test]
fn test_cached_doc_lifecycle_and_invalidation() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    let steps: Vec<OrganizeStep> = (0..10)
        .map(|_| OrganizeStep::ExistingPage {
            page_index: 0,
            rotate_delta: 0,
        })
        .collect();
    let org = mgr.organize_pages(&info.doc_id, &steps).expect("10 pages");
    assert_eq!(org.page_count, 10);

    // Repeated reads hit OwnedDoc LRU cache
    for p in 0..5 {
        let png = mgr.render_thumbnail_png(&info.doc_id, p, 240).expect("thumb");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let _ = mgr.list_page_objects(&info.doc_id, p).expect("objs");
    }

    // Mutate page 0 -> must invalidate cache
    mgr.add_text_object(
        &info.doc_id,
        0,
        "CACHE_INVALIDATED_OK",
        0.1,
        0.1,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("add text");
    let txt = mgr.extract_page_text(&info.doc_id, 0).expect("extract");
    assert!(txt.contains("CACHE_INVALIDATED_OK"));

    // Undo -> must invalidate cache and restore empty text
    mgr.undo(&info.doc_id).expect("undo");
    let txt_after_undo = mgr.extract_page_text(&info.doc_id, 0).expect("extract undo");
    assert!(!txt_after_undo.contains("CACHE_INVALIDATED_OK"));

    mgr.close_doc(&info.doc_id);
}

#[test]
fn test_object_4corner_resize_style_drawmode_and_zorder_pixels() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 400.0).expect("blank");

    // 1. Insert stroke-only rect (fill alpha = 0)
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.25,
            y: 0.25,
            w: 0.5,
            h: 0.5,
        },
        [0, 0, 0, 0],
        [0, 0, 0, 255],
        2.0,
    )
    .expect("insert stroke rect");

    // 2. Enable solid GREEN fill via set_object_style (FPDFPath_SetDrawMode)
    mgr.set_object_style(&info.doc_id, 0, 0, Some([20, 210, 40, 255]), None, None)
        .expect("set green fill");

    let b1 = mgr.get_raw_bytes(&info.doc_id).expect("bytes 1");
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, b1, None)?;
        let (w, h, bgra) = render_page_bgra(api, &doc, 0, 0.5, 512)?;
        let idx = (((h / 2) * w + (w / 2)) * 4) as usize;
        assert!(
            bgra[idx + 1] > 180 && bgra[idx + 2] < 60 && bgra[idx] < 60,
            "Center must be GREEN after enabling fill"
        );
        Ok(())
    })
    .expect("verify green fill");

    // 3. Insert BLUE rect on top -> center becomes BLUE -> send back -> center becomes GREEN
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.25,
            y: 0.25,
            w: 0.5,
            h: 0.5,
        },
        [20, 40, 230, 255],
        [0, 0, 0, 0],
        0.0,
    )
    .expect("insert blue rect");

    let b2 = mgr.get_raw_bytes(&info.doc_id).expect("bytes 2");
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, b2, None)?;
        let (w, h, bgra) = render_page_bgra(api, &doc, 0, 0.5, 512)?;
        let idx = (((h / 2) * w + (w / 2)) * 4) as usize;
        assert!(bgra[idx] > 180 && bgra[idx + 1] < 80, "Center must be BLUE");
        Ok(())
    })
    .expect("verify blue on top");

    mgr.delete_object(&info.doc_id, 0, 1)
        .expect("delete blue rect");
    let b3 = mgr.get_raw_bytes(&info.doc_id).expect("bytes 3");
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, b3, None)?;
        let (w, h, bgra) = render_page_bgra(api, &doc, 0, 0.5, 512)?;
        let idx = (((h / 2) * w + (w / 2)) * 4) as usize;
        assert!(
            bgra[idx + 1] > 180 && bgra[idx] < 60,
            "Center must be GREEN again after deleting blue rect, got BGRA=({},{},{},{})",
            bgra[idx],
            bgra[idx + 1],
            bgra[idx + 2],
            bgra[idx + 3]
        );
        Ok(())
    })
    .expect("verify green on top");

    // 4. NW corner resize: expand by 1.5x while keeping bottom-right pinned
    let objs_before = mgr.list_page_objects(&info.doc_id, 0).expect("objs before");
    let r0 = objs_before[0].norm_rect;
    let orig_right = r0.x + r0.w;
    let orig_bottom = r0.y + r0.h;
    let sx = 1.5f32;
    let sy = 1.5f32;
    let dx_center = -(r0.w * (sx - 1.0)) * 0.5;
    let dy_center = -(r0.h * (sy - 1.0)) * 0.5;
    mgr.transform_object(&info.doc_id, 0, 0, dx_center, dy_center, sx, sy, 0.0)
        .expect("nw resize");
    let objs_after = mgr.list_page_objects(&info.doc_id, 0).expect("objs after");
    let r1 = objs_after[0].norm_rect;
    assert!(
        ((r1.x + r1.w) - orig_right).abs() < 0.02,
        "NW resize should keep right edge pinned: {} vs {}",
        r1.x + r1.w,
        orig_right
    );
    assert!(
        ((r1.y + r1.h) - orig_bottom).abs() < 0.02,
        "NW resize should keep bottom edge pinned: {} vs {}",
        r1.y + r1.h,
        orig_bottom
    );
    assert!(r1.x < r0.x - 0.1 && r1.y < r0.y - 0.1);
}

#[test]
fn test_get_page_text_map_extracts_chars_and_bounds() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Bản vẽ Tiếng Việt",
        0.15,
        0.2,
        "Arial",
        false,
        false,
        16.0,
        [0, 0, 0, 255],
    )
    .expect("add text");
    let map = mgr.get_page_text_map(&info.doc_id, 0).expect("text map");
    assert!(map.text.contains("Bản vẽ"));
    assert_eq!(map.text.chars().count(), map.rects.len());
    assert!(map.rects.iter().any(|r| r[2] > 0.001 && r[3] > 0.001));
}

#[test]
fn test_export_images_and_text_files() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 400.0).expect("blank");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "ExportCheck123",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        16.0,
        [10, 20, 30, 255],
    )
    .expect("text");

    let dir = std::env::temp_dir().join(format!("rustpdf_exp_{}", uuid::Uuid::new_v4()));
    let pngs = mgr
        .export_pages_to_images(&info.doc_id, &[0], &dir.to_string_lossy(), "png", 150)
        .expect("export png");
    assert_eq!(pngs.len(), 1);
    assert!(std::fs::metadata(&pngs[0]).unwrap().len() > 200);

    let jpgs = mgr
        .export_pages_to_images(&info.doc_id, &[0], &dir.to_string_lossy(), "jpg", 150)
        .expect("export jpg");
    assert_eq!(jpgs.len(), 1);
    assert!(std::fs::metadata(&jpgs[0]).unwrap().len() > 200);

    let txt_path = dir.join("out.txt");
    mgr.export_doc_to_text(&info.doc_id, &[0], &txt_path.to_string_lossy())
        .expect("export txt");
    let txt = std::fs::read_to_string(&txt_path).expect("read txt");
    assert!(txt.contains("ExportCheck123"));
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_metadata_and_password_encrypt_decrypt_roundtrip() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    mgr.set_doc_metadata(
        &info.doc_id,
        &crate::types::PdfMetadataUpdate {
            title: "Hồ sơ thiết kế".to_string(),
            author: "Ban QLDA".to_string(),
            subject: "Bản vẽ".to_string(),
            keywords: "CAD, PDF".to_string(),
        },
    )
    .expect("set meta");

    let meta = mgr.get_doc_metadata(&info.doc_id).expect("get meta");
    assert_eq!(meta.title, "Hồ sơ thiết kế");
    assert_eq!(meta.author, "Ban QLDA");
    assert!(!meta.is_encrypted);

    // Encrypt with password
    mgr.set_doc_password(&info.doc_id, Some("MatKhau123".to_string()))
        .expect("encrypt");
    let meta_enc = mgr.get_doc_metadata(&info.doc_id).expect("meta enc");
    assert!(meta_enc.is_encrypted);

    let dir = std::env::temp_dir().join(format!("rustpdf_sec_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let enc_path = dir.join("locked.pdf");
    mgr.save_doc(&info.doc_id, Some(&enc_path.to_string_lossy()))
        .expect("save locked");

    // Opening without password fails with LoadFailed(4)
    let err_no_pw = mgr.open_pdf(&enc_path.to_string_lossy(), None).unwrap_err();
    assert!(matches!(err_no_pw, crate::types::PdfError::LoadFailed(4)));

    // Opening with password succeeds and preserves metadata
    let reopened = mgr
        .open_pdf(&enc_path.to_string_lossy(), Some("MatKhau123".to_string()))
        .expect("reopen locked");
    let meta2 = mgr.get_doc_metadata(&reopened.doc_id).expect("meta2");
    assert_eq!(meta2.title, "Hồ sơ thiết kế");
    assert!(meta2.is_encrypted);

    // Remove password
    mgr.set_doc_password(&reopened.doc_id, None)
        .expect("remove pw");
    let unlocked_path = dir.join("unlocked.pdf");
    mgr.save_doc(&reopened.doc_id, Some(&unlocked_path.to_string_lossy()))
        .expect("save unlocked");
    let reopened_free = mgr
        .open_pdf(&unlocked_path.to_string_lossy(), None)
        .expect("open unlocked");
    assert!(!mgr.get_doc_metadata(&reopened_free.doc_id).unwrap().is_encrypted);
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_annotations_all_6_types_delete_and_flatten() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 400.0).expect("blank");

    // 1. Highlight
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Highlight {
            rects: vec![NormRect {
                x: 0.1,
                y: 0.1,
                w: 0.3,
                h: 0.08,
            }],
            color_rgba: [255, 230, 0, 140],
        },
    )
    .expect("highlight");

    // 2. Underline
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Underline {
            rects: vec![NormRect {
                x: 0.1,
                y: 0.25,
                w: 0.3,
                h: 0.06,
            }],
            color_rgba: [0, 180, 60, 255],
        },
    )
    .expect("underline");

    // 3. Sticky Note
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Note {
            x: 0.2,
            y: 0.45,
            contents: "Kiểm tra lại kích thước".to_string(),
            color_rgba: [255, 200, 0, 255],
        },
    )
    .expect("note");

    // 4. Arrow
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Arrow {
            start: [0.55, 0.2],
            end: [0.85, 0.2],
            color_rgba: [220, 30, 30, 255],
            stroke_width: 4.0,
            label: Some("3.50 m".to_string()),
        },
    )
    .expect("arrow");

    // 5. Ink signature
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Ink {
            strokes: vec![vec![[0.15, 0.7], [0.45, 0.78], [0.7, 0.68]]],
            color_rgba: [20, 70, 210, 255],
            stroke_width: 3.0,
        },
    )
    .expect("ink");

    // 6. Stamp with white background removal
    let mut img = image::RgbaImage::from_pixel(24, 24, image::Rgba([255, 255, 255, 255]));
    for y in 6..18 {
        for x in 6..18 {
            img.put_pixel(x, y, image::Rgba([210, 25, 25, 255]));
        }
    }
    let mut png_bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Stamp {
            image_path: None,
            png_bytes: Some(png_bytes),
            rect: NormRect {
                x: 0.55,
                y: 0.55,
                w: 0.25,
                h: 0.25,
            },
            remove_white_bg: true,
            white_threshold: 235,
        },
    )
    .expect("stamp");

    let list = mgr.list_page_annotations(&info.doc_id, 0).expect("list annots");
    assert_eq!(list.len(), 6);
    assert_eq!(list[2].contents.as_deref(), Some("Kiểm tra lại kích thước"));

    // Delete first annotation
    mgr.delete_page_annotation(&info.doc_id, 0, 0).expect("del annot");
    assert_eq!(mgr.list_page_annotations(&info.doc_id, 0).unwrap().len(), 5);

    // Flatten remaining annotations into page content
    mgr.flatten_page_annotations(&info.doc_id, &[0]).expect("flatten");
    assert_eq!(mgr.list_page_annotations(&info.doc_id, 0).unwrap().len(), 0);
}

#[test]
fn test_compress_pdf_reduces_high_res_image_pdf_size() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    // Create a large 1200x1200 noisy image so Strong compression downsamples it sharply
    let mut img = image::RgbImage::new(1200, 1200);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let v = (((x * 37) ^ (y * 19)) & 0xFF) as u8;
        *px = image::Rgb([v, (v.wrapping_mul(3)), (255 - v)]);
    }
    let dir = std::env::temp_dir().join(format!("rustpdf_cmp_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("big.png");
    img.save(&img_path).unwrap();

    mgr.insert_image_object(
        &info.doc_id,
        0,
        &img_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.4,
            h: 0.4,
        },
    )
    .expect("insert big img");

    let res = mgr
        .compress_pdf(&info.doc_id, crate::types::CompressPreset::Strong)
        .expect("compress");
    assert!(
        res.compressed_bytes * 2 < res.original_bytes,
        "Expected >50% compression, orig={} compressed={}",
        res.original_bytes,
        res.compressed_bytes
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_list_printers_enumerates_without_panic() {
    let mgr = DocumentManager::new();
    let printers = mgr.list_printers().expect("list_printers");
    let _ = printers.len();
}

#[test]
fn test_ocr_invisible_and_occluded_text_excluded_from_editable_objects() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    // 1. Add text that will be occluded behind a full-page scanned image (idx 0)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Hidden Behind Scan",
        0.2,
        0.3,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("occluded text");

    // 2. Insert full-page scanned image on top of idx 0 (idx 1)
    let dir = std::env::temp_dir().join(format!("rustpdf_ocr_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("scan.png");
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([245, 245, 245, 255]));
    img.save(&img_path).unwrap();
    mgr.insert_image_object(
        &info.doc_id,
        0,
        &img_path.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert scan image");

    // 3. Add transparent OCR text on top of the scan (alpha = 0, idx 2)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Transparent OCR",
        0.2,
        0.4,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 0],
    )
    .expect("transparent text");

    // 4. Add visible foreground text (idx 3) and then mark another text as invisible 3 Tr (idx 4)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Visible Editable Text",
        0.2,
        0.55,
        "Arial",
        false,
        false,
        14.0,
        [20, 20, 20, 255],
    )
    .expect("visible text");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Invisible 3Tr OCR",
        0.2,
        0.7,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("invisible 3Tr text");

    // Set render mode = 3 (INVISIBLE) on the last text object via PDFium FFI and reopen in DocumentManager
    let raw = mgr.get_raw_bytes(&info.doc_id).expect("raw bytes");
    let modified = with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, raw, None)?;
        let page = crate::pdfium_ffi::OwnedPage::load(api, doc.doc, 0)?;
        let cnt = unsafe { (api.fpdf_page_count_objects)(page.page) };
        let last_obj = unsafe { (api.fpdf_page_get_object)(page.page, cnt - 1) };
        unsafe {
            (api.fpdf_text_obj_set_text_render_mode)(
                last_obj,
                crate::pdfium_ffi::FPDF_TEXTRENDERMODE_INVISIBLE,
            );
            (api.fpdf_page_generate_content)(page.page);
        }
        drop(page);
        doc.save_to_bytes()
    })
    .expect("mark 3 Tr");

    let doc2 = mgr.open_bytes("ocr_test.pdf", modified).expect("reopen ocr_test");
    let objs = mgr.list_page_objects(&doc2.doc_id, 0).expect("list objs");
    let text_objs: Vec<_> = objs.iter().filter(|o| o.obj_type == "text").collect();
    let img_objs: Vec<_> = objs.iter().filter(|o| o.obj_type == "image").collect();
    assert_eq!(img_objs.len(), 1, "Scanned image must still be listed for Edit Objects");
    assert_eq!(
        text_objs.len(),
        1,
        "Only visible foreground text should be editable, got: {:?}",
        text_objs.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
    assert_eq!(
        text_objs[0].text.as_deref().map(|s| s.replace('\u{a0}', " ")),
        Some("Visible Editable Text".to_string())
    );

    // Reading/copying text must still see the OCR text
    let extracted = mgr.extract_page_text(&doc2.doc_id, 0).expect("extract");
    assert!(extracted.contains("Invisible 3Tr OCR"));
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_render_page_tile_subregion_pixels() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(200.0, 200.0).expect("blank");
    // Place bright red rect in bottom-right UI region x=0.75..0.95, y=0.75..0.95
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.75,
            y: 0.75,
            w: 0.20,
            h: 0.20,
        },
        [255, 0, 0, 255],
        [255, 0, 0, 255],
        0.0,
    )
    .expect("rect");

    // Virtual full page = 2000x2000; render bottom-right 600x600 tile [1400..2000, 1400..2000]
    let png = mgr
        .render_page_tile_png(&info.doc_id, 0, 2000, 2000, 1400, 1400, 600, 600)
        .expect("tile png");
    let img = image::load_from_memory(&png).expect("decode tile").to_rgb8();
    assert_eq!(img.width(), 600);
    assert_eq!(img.height(), 600);
    // Local (200, 200) -> virtual (1600, 1600) -> norm (0.80, 0.80) -> RED
    let p_in = img.get_pixel(200, 200);
    assert!(p_in[0] > 200 && p_in[1] < 40 && p_in[2] < 40, "Expected RED inside rect, got {:?}", p_in);
    // Local (30, 30) -> virtual (1430, 1430) -> norm (0.715, 0.715) -> WHITE
    let p_out = img.get_pixel(30, 30);
    assert!(p_out[0] > 240 && p_out[1] > 240 && p_out[2] > 240, "Expected WHITE outside rect, got {:?}", p_out);
}

#[test]
fn test_update_page_annotation_move_resize_recolor_and_contents() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 400.0).expect("blank");

    // 1. Add a sticky note and update its contents, color, and rect
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Note {
            x: 0.2,
            y: 0.2,
            contents: "Old Note".to_string(),
            color_rgba: [255, 200, 0, 255],
        },
    )
    .expect("add note");

    mgr.update_page_annotation(
        &info.doc_id,
        0,
        0,
        Some(NormRect {
            x: 0.5,
            y: 0.5,
            w: 0.1,
            h: 0.1,
        }),
        Some([30, 140, 240, 255]),
        Some("Updated Vietnamese Ghi chú".to_string()),
    )
    .expect("update note");

    let annots = mgr.list_page_annotations(&info.doc_id, 0).expect("list");
    assert_eq!(annots.len(), 1);
    assert_eq!(annots[0].contents.as_deref(), Some("Updated Vietnamese Ghi chú"));
    assert_eq!(annots[0].color_rgba[0], 30);
    assert!((annots[0].norm_rect.x - 0.5).abs() < 0.03);

    // Undo restores old note contents
    mgr.undo(&info.doc_id).expect("undo");
    let annots_undo = mgr.list_page_annotations(&info.doc_id, 0).expect("list undo");
    assert_eq!(annots_undo[0].contents.as_deref(), Some("Old Note"));

    // 2. Add a Stamp (red square) in top-left, then move & resize it to bottom-right
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([230, 20, 20, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Stamp {
            image_path: None,
            png_bytes: Some(png_bytes),
            rect: NormRect {
                x: 0.05,
                y: 0.05,
                w: 0.2,
                h: 0.2,
            },
            remove_white_bg: false,
            white_threshold: 240,
        },
    )
    .expect("add stamp");

    mgr.update_page_annotation(
        &info.doc_id,
        0,
        1,
        Some(NormRect {
            x: 0.65,
            y: 0.65,
            w: 0.25,
            h: 0.25,
        }),
        None,
        None,
    )
    .expect("move stamp");

    let bytes = mgr.get_raw_bytes(&info.doc_id).expect("bytes");
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes, None)?;
        let (w, h, bgra) = render_page_bgra(api, &doc, 0, 0.5, 512)?;
        // Old position (0.15, 0.15) should now be WHITE
        let ox = ((w as f32) * 0.15) as u32;
        let oy = ((h as f32) * 0.15) as u32;
        let oidx = ((oy * w + ox) * 4) as usize;
        assert!(
            bgra[oidx + 2] > 240 && bgra[oidx + 1] > 240 && bgra[oidx] > 240,
            "Old stamp area should be WHITE"
        );
        // New position (0.77, 0.77) should now be RED
        let nx = ((w as f32) * 0.77) as u32;
        let ny = ((h as f32) * 0.77) as u32;
        let nidx = ((ny * w + nx) * 4) as usize;
        assert!(
            bgra[nidx + 2] > 180 && bgra[nidx] < 60,
            "New stamp area should be RED, got BGRA=({},{},{},{})",
            bgra[nidx],
            bgra[nidx + 1],
            bgra[nidx + 2],
            bgra[nidx + 3]
        );
        Ok(())
    })
    .expect("verify moved stamp pixels");
}

#[test]
fn test_digital_sign_self_signed_verify_and_tamper_detection() {
    let mgr = DocumentManager::new();
    let _certs = mgr.list_signing_certs().expect("list_signing_certs");

    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Contract Document Ready For Digital Signature",
        0.1,
        0.15,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("add text");

    let signed_info = mgr
        .sign_pdf(
            &info.doc_id,
            &crate::types::SignPdfReq {
                source: crate::types::SignCertSource::SelfSigned {
                    common_name: "RustPDF Test Signer".to_string(),
                },
                page_index: 0,
                rect: NormRect {
                    x: 0.55,
                    y: 0.75,
                    w: 0.35,
                    h: 0.14,
                },
                signer_label: "RustPDF Test Signer".to_string(),
                reason: "Approved".to_string(),
                location: "Hanoi".to_string(),
                stamp_png_bytes: None,
            },
        )
        .expect("sign_pdf");
    assert!(signed_info.can_undo);

    let sigs = mgr
        .verify_pdf_signatures(&info.doc_id)
        .expect("verify_pdf_signatures");
    assert_eq!(sigs.len(), 1, "Expected 1 embedded PKCS#7 signature");
    assert!(sigs[0].byte_range_valid, "ByteRange must be valid");
    assert!(sigs[0].crypto_valid, "PKCS#7 crypto signature must be valid");
    assert_eq!(sigs[0].sub_filter, "adbe.pkcs7.detached");
    assert_eq!(sigs[0].reason, "Approved");
    assert_eq!(sigs[0].location, "Hanoi");
    assert!(sigs[0].signer_cn.contains("RustPDF Test Signer"));

    // Tamper 1 byte inside the signed region and confirm crypto_valid becomes false!
    let mut tampered = mgr.get_raw_bytes(&info.doc_id).expect("raw bytes");
    // Flip a byte near byte 10 (inside the PDF header/first object, always inside ByteRange[0..l1])
    tampered[12] ^= 0x01;
    let tampered_sigs =
        crate::signing::verify_pdf_signatures(&tampered).expect("verify tampered");
    assert_eq!(tampered_sigs.len(), 1);
    assert!(
        !tampered_sigs[0].crypto_valid,
        "Mutating 1 byte MUST invalidate PKCS#7 signature!"
    );

    // Undo restores unsigned state
    mgr.undo(&info.doc_id).expect("undo sign");
    let sigs_after_undo = mgr
        .verify_pdf_signatures(&info.doc_id)
        .expect("verify after undo");
    assert_eq!(sigs_after_undo.len(), 0);
}

#[test]
fn test_apply_redactions_removes_text_and_scrubs_image() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 400.0).expect("blank");

    mgr.add_text_object(
        &info.doc_id,
        0,
        "SECRET_TOKEN_98765",
        0.1,
        0.15,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("secret text");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "PUBLIC_KEEP_12345",
        0.1,
        0.8,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("public text");

    // Insert bright red image in middle [0.2..0.8, 0.35..0.65]
    let dir = std::env::temp_dir().join(format!("rustpdf_redact_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("red.png");
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([240, 20, 20, 255]));
    img.save(&img_path).unwrap();
    mgr.insert_image_object(
        &info.doc_id,
        0,
        &img_path.to_string_lossy(),
        NormRect {
            x: 0.2,
            y: 0.35,
            w: 0.6,
            h: 0.3,
        },
    )
    .expect("insert red img");

    // Redact secret text area and center of the red image
    mgr.apply_redactions(
        &info.doc_id,
        0,
        &[
            NormRect {
                x: 0.05,
                y: 0.08,
                w: 0.7,
                h: 0.14,
            },
            NormRect {
                x: 0.4,
                y: 0.45,
                w: 0.2,
                h: 0.1,
            },
        ],
        [0, 0, 0, 255],
    )
    .expect("apply_redactions");

    let text_after = mgr.extract_page_text(&info.doc_id, 0).expect("extract");
    assert!(
        !text_after.contains("SECRET_TOKEN_98765"),
        "Redacted text MUST be permanently removed from PDF text layer: {}",
        text_after
    );
    assert!(
        text_after.contains("PUBLIC_KEEP_12345"),
        "Non-redacted text must remain intact: {}",
        text_after
    );

    // Verify center pixel (0.5, 0.5) is BLACK
    let bytes = mgr.get_raw_bytes(&info.doc_id).expect("bytes");
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes, None)?;
        let (w, h, bgra) = render_page_bgra(api, &doc, 0, 0.5, 512)?;
        let idx = (((h / 2) * w + (w / 2)) * 4) as usize;
        assert!(
            bgra[idx] < 20 && bgra[idx + 1] < 20 && bgra[idx + 2] < 20,
            "Redacted image center must be BLACK, got BGRA=({},{},{},{})",
            bgra[idx],
            bgra[idx + 1],
            bgra[idx + 2],
            bgra[idx + 3]
        );
        Ok(())
    })
    .expect("verify redacted pixels");

    // Undo restores secret text
    mgr.undo(&info.doc_id).expect("undo redaction");
    let text_undo = mgr.extract_page_text(&info.doc_id, 0).expect("extract undo");
    assert!(text_undo.contains("SECRET_TOKEN_98765"));

    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_save_doc_variant_flatten_compress_and_encrypt() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 400.0).expect("blank");

    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::types::CreateAnnotationReq::Note {
            x: 0.3,
            y: 0.3,
            contents: "Will be flattened".to_string(),
            color_rgba: [255, 220, 0, 255],
        },
    )
    .expect("add note");

    let dir = std::env::temp_dir().join(format!("rustpdf_var_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let out_path = dir.join("variant.pdf");

    mgr.save_doc_variant(
        &info.doc_id,
        &out_path.to_string_lossy(),
        true,
        Some(crate::types::CompressPreset::Balanced),
        Some("SecretPass42".to_string()),
    )
    .expect("save_doc_variant");

    assert!(out_path.is_file());

    // Opening without password must fail with LoadFailed(4)
    let err = mgr.open_pdf(&out_path.to_string_lossy(), None).unwrap_err();
    assert!(matches!(err, crate::types::PdfError::LoadFailed(4)));

    // Opening with password succeeds and has 0 unflattened annotations
    let reopened = mgr
        .open_pdf(
            &out_path.to_string_lossy(),
            Some("SecretPass42".to_string()),
        )
        .expect("reopen variant");
    assert_eq!(
        mgr.list_page_annotations(&reopened.doc_id, 0).unwrap().len(),
        0,
        "Annotations must be flattened in variant"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_ocr_languages_and_searchable_layer_on_rasterized_pdf() {
    let mgr = DocumentManager::new();
    let langs = mgr.list_ocr_languages().expect("list_ocr_languages");
    if langs.is_empty() {
        // Gracefully skip OCR assertion if 0 Windows OCR language packs are installed
        return;
    }

    // 1. Create a source PDF with large crisp "RUSTPDF" text and rasterize it to PNG
    let src = mgr.create_blank_pdf(500.0, 220.0).expect("src blank");
    mgr.add_text_object(
        &src.doc_id,
        0,
        "RUSTPDF",
        0.15,
        0.25,
        "Arial",
        true,
        false,
        54.0,
        [0, 0, 0, 255],
    )
    .expect("add big text");

    let png_bytes = mgr.render_page_png(&src.doc_id, 0, 2.0).expect("render png");
    let dir = std::env::temp_dir().join(format!("rustpdf_ocr_win_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let png_path = dir.join("scan.png");
    std::fs::write(&png_path, &png_bytes).unwrap();

    // 2. Build a pure-image scanned PDF (0 text objects)
    let scan = mgr.create_blank_pdf(500.0, 220.0).expect("scan blank");
    mgr.insert_image_object(
        &scan.doc_id,
        0,
        &png_path.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert scan");
    assert!(
        mgr.extract_page_text(&scan.doc_id, 0)
            .unwrap()
            .trim()
            .is_empty(),
        "Scanned image PDF must initially have no text"
    );

    // 3. Run Windows WinRT OCR with embed_searchable_layer = true
    let ocr_res = mgr
        .ocr_pages(
            &scan.doc_id,
            &crate::types::OcrPagesReq {
                pages: vec![0],
                lang_tag: None,
                embed_searchable_layer: true,
            },
        )
        .expect("ocr_pages");
    assert_eq!(ocr_res.pages_processed, 1);
    assert!(
        ocr_res.recognized_text.to_ascii_uppercase().contains("RUSTPDF"),
        "OCR should recognize RUSTPDF, got: {:?}",
        ocr_res.recognized_text
    );

    // 4. Verify searchable text layer is extractable while invisible to list_page_objects
    let extracted = mgr.extract_page_text(&scan.doc_id, 0).expect("extract after ocr");
    assert!(
        extracted.to_ascii_uppercase().contains("RUSTPDF"),
        "Searchable OCR text layer must be extractable, got: {:?}",
        extracted
    );
    let objs = mgr.list_page_objects(&scan.doc_id, 0).expect("list objs");
    let editable_texts: Vec<_> = objs.iter().filter(|o| o.obj_type == "text").collect();
    assert!(
        editable_texts.is_empty(),
        "Invisible OCR text (3 Tr) must NOT pollute editable list_page_objects"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn test_paragraph_clustering_reflow_wrap_and_push_below() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");

    // Paragraph 1 (2 close lines at y=0.10 and y=0.118)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "First line of the opening paragraph.",
        0.1,
        0.10,
        "Arial",
        false,
        false,
        12.0,
        [20, 20, 20, 255],
    )
    .expect("p1 line 1");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Second line right below it.",
        0.1,
        0.118,
        "Arial",
        false,
        false,
        12.0,
        [20, 20, 20, 255],
    )
    .expect("p1 line 2");

    // Paragraph 2 further down at y=0.22
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Lower section heading below paragraph.",
        0.1,
        0.22,
        "Arial",
        true,
        false,
        14.0,
        [20, 20, 20, 255],
    )
    .expect("p2");

    let paras_before = mgr
        .list_page_paragraphs(&info.doc_id, 0)
        .expect("list_page_paragraphs");
    assert_eq!(paras_before.len(), 2, "Expected 2 paragraphs");
    assert_eq!(paras_before[0].line_count, 2);
    assert_eq!(paras_before[0].obj_indices.len(), 2);
    let p2_y_before = paras_before[1].norm_rect.y;

    // Replace paragraph 1 with much longer text constrained to 180pt width -> wraps into 5+ lines and pushes p2 down
    let long_text = "Đây là đoạn văn bản tiếng Việt dài hơn rất nhiều để kiểm tra tính năng tự động xuống dòng theo độ rộng cột và đẩy đoạn bên dưới xuống mà không bị chồng chéo chữ.";
    mgr.replace_paragraph_text(
        &info.doc_id,
        &crate::types::ReplaceParagraphReq {
            page_index: 0,
            obj_indices: paras_before[0].obj_indices.clone(),
            column_width_pt: 180.0,
            orig_norm_rect: paras_before[0].norm_rect,
            new_text: long_text.to_string(),
            font_family: "Arial".to_string(),
            bold: false,
            italic: false,
            font_size: 12.0,
            fill_rgba: [20, 20, 20, 255],
            push_below: true,
            align: None,
            line_spacing_pt: None,
            angle_deg: None,
            first_baseline_norm: None,
            runs: None,
            keep_lines: false,
            wrap: None,
        },
    )
    .expect("replace_paragraph_text");

    let paras_after = mgr
        .list_page_paragraphs(&info.doc_id, 0)
        .expect("list_page_paragraphs after");
    assert_eq!(paras_after.len(), 2, "Should still have 2 coherent paragraphs");
    assert!(
        paras_after[0].line_count >= 4,
        "Long text wrapped to 180pt must produce >= 4 lines, got {}",
        paras_after[0].line_count
    );
    let p2_y_after = paras_after[1].norm_rect.y;
    assert!(
        p2_y_after > p2_y_before + 0.02,
        "Lower paragraph must be pushed down: before={}, after={}",
        p2_y_before,
        p2_y_after
    );

    let extracted = mgr.extract_page_text(&info.doc_id, 0).expect("extract");
    assert!(!extracted.contains("First line of the opening paragraph"));
    assert!(extracted.contains("tiếng Việt"));
    assert!(extracted.contains("Lower section heading"));
}

#[test]
fn test_no_color_fill_stroke_and_shape_text_2d_alignment_and_transform() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");
    let rect = NormRect {
        x: 0.15,
        y: 0.15,
        w: 0.70,
        h: 0.40,
    };

    // 1. Insert rectangle with solid blue fill + red border
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        rect,
        [40, 120, 220, 255],
        [220, 40, 40, 255],
        3.0,
    )
    .expect("insert rect");

    // Helper: count dark ink pixels (r,g,b < 90) inside a normalized box region
    let count_dark = |png: &[u8], nx0: f32, ny0: f32, nx1: f32, ny1: f32| -> usize {
        let img = image::load_from_memory(png).expect("decode").to_rgb8();
        let (w, h) = (img.width() as f32, img.height() as f32);
        let x0 = ((nx0 * w).max(0.0) as u32).min(img.width().saturating_sub(1));
        let y0 = ((ny0 * h).max(0.0) as u32).min(img.height().saturating_sub(1));
        let x1 = ((nx1 * w).ceil() as u32).min(img.width());
        let y1 = ((ny1 * h).ceil() as u32).min(img.height());
        let mut cnt = 0usize;
        for py in y0..y1 {
            for px in x0..x1 {
                let p = img.get_pixel(px, py);
                if p[0] < 90 && p[1] < 90 && p[2] < 90 {
                    cnt += 1;
                }
            }
        }
        cnt
    };

    // 2. Set Fill to No Color (alpha=0) -> interior becomes pure white, border remains red
    mgr.set_object_style(&info.doc_id, 0, 0, Some([40, 120, 220, 0]), None, None)
        .expect("no fill");
    let objs_nf = mgr.list_page_objects(&info.doc_id, 0).expect("list no fill");
    assert_eq!(objs_nf.len(), 1);
    assert_eq!(objs_nf[0].fill_rgba[3], 0, "Fill must report alpha=0");
    assert_eq!(objs_nf[0].stroke_rgba[3], 255, "Stroke must stay visible");
    let png_nf = mgr.render_page_png(&info.doc_id, 0, 1.0).expect("render no fill");
    let img_nf = image::load_from_memory(&png_nf).expect("dec").to_rgb8();
    let center_px = img_nf.get_pixel(img_nf.width() / 2, (img_nf.height() as f32 * 0.35) as u32);
    assert!(
        center_px[0] > 245 && center_px[1] > 245 && center_px[2] > 245,
        "Interior of no-fill rect must be white paper, got {:?}",
        center_px
    );

    // 3. Set Stroke to No Color too (BOTH Fill=No Color & Stroke=No Color!) -> shape must survive!
    mgr.set_object_style(&info.doc_id, 0, 0, None, Some([220, 40, 40, 0]), None)
        .expect("no stroke");
    let objs_both = mgr
        .list_page_objects(&info.doc_id, 0)
        .expect("list both no color");
    assert_eq!(
        objs_both.len(),
        1,
        "Transparent borderless shape must NOT be dropped by GenerateContent"
    );
    assert_eq!(objs_both[0].fill_rgba[3], 0);
    assert_eq!(objs_both[0].stroke_rgba[3], 0);

    // 4. Re-enable stroke and set Vietnamese text centered both horizontally & vertically
    mgr.set_object_style(&info.doc_id, 0, 0, None, Some([217, 74, 39, 255]), Some(2.0))
        .expect("restore stroke");
    let base_spec = crate::types::ShapeTextSpec {
        text: "CỘNG HÒA\nĐộc lập".to_string(),
        font_family: "Arial".to_string(),
        font_size: 20.0,
        bold: true,
        italic: false,
        color_rgba: [15, 15, 15, 255],
        h_align: "center".to_string(),
        v_align: "middle".to_string(),
    };
    mgr.set_shape_text(&info.doc_id, 0, 0, base_spec.clone())
        .expect("set_shape_text center/middle");

    let objs_txt = mgr.list_page_objects(&info.doc_id, 0).expect("list with text");
    assert_eq!(
        objs_txt.len(),
        1,
        "Shape child text lines must stay grouped with shape (not standalone objects)"
    );
    let st = objs_txt[0]
        .shape_text
        .as_ref()
        .expect("shape_text metadata must round-trip via PDF Marked Content");
    assert_eq!(st.text, "CỘNG HÒA\nĐộc lập");
    assert_eq!(st.h_align, "center");
    assert_eq!(st.v_align, "middle");

    let extracted = mgr.extract_page_text(&info.doc_id, 0).expect("extract text");
    assert!(extracted.contains("CỘNG HÒA"), "extracted={extracted}");
    assert!(extracted.contains("Độc lập"), "extracted={extracted}");

    let png_cm = mgr.render_page_png(&info.doc_id, 0, 1.0).expect("render cm");
    let dark_center = count_dark(&png_cm, 0.32, 0.26, 0.68, 0.44);
    let dark_tl_cm = count_dark(&png_cm, 0.16, 0.16, 0.34, 0.25);
    assert!(
        dark_center > 80 && dark_tl_cm == 0,
        "Center/Middle text must render in center ({dark_center}), not top-left ({dark_tl_cm})"
    );

    // 5. Switch alignment to Left + Top -> dark ink shifts into top-left quadrant
    let mut lt_spec = base_spec.clone();
    lt_spec.h_align = "left".to_string();
    lt_spec.v_align = "top".to_string();
    mgr.set_shape_text(&info.doc_id, 0, 0, lt_spec)
        .expect("set_shape_text left/top");
    let png_lt = mgr.render_page_png(&info.doc_id, 0, 1.0).expect("render lt");
    let dark_tl_lt = count_dark(&png_lt, 0.16, 0.16, 0.45, 0.26);
    let dark_br_lt = count_dark(&png_lt, 0.55, 0.44, 0.84, 0.54);
    assert!(
        dark_tl_lt > 80 && dark_br_lt == 0,
        "Left/Top text must appear in top-left ({dark_tl_lt}), not bottom-right ({dark_br_lt})"
    );

    // 6. Switch alignment to Right + Bottom -> dark ink shifts into bottom-right quadrant
    let mut rb_spec = base_spec;
    rb_spec.h_align = "right".to_string();
    rb_spec.v_align = "bottom".to_string();
    mgr.set_shape_text(&info.doc_id, 0, 0, rb_spec)
        .expect("set_shape_text right/bottom");
    let png_rb = mgr.render_page_png(&info.doc_id, 0, 1.0).expect("render rb");
    let dark_br_rb = count_dark(&png_rb, 0.55, 0.44, 0.84, 0.54);
    let dark_tl_rb = count_dark(&png_rb, 0.16, 0.16, 0.45, 0.26);
    assert!(
        dark_br_rb > 80 && dark_tl_rb == 0,
        "Right/Bottom text must appear in bottom-right ({dark_br_rb}), not top-left ({dark_tl_rb})"
    );

    // 7. Move shape down by dy=+0.30 -> shape text automatically moves & re-lays out with it!
    mgr.transform_object(&info.doc_id, 0, 0, 0.0, 0.30, 1.0, 1.0, 0.0)
        .expect("transform shape");
    let png_moved = mgr.render_page_png(&info.doc_id, 0, 1.0).expect("render moved");
    let dark_old_br = count_dark(&png_moved, 0.55, 0.44, 0.84, 0.54);
    let dark_new_br = count_dark(&png_moved, 0.55, 0.74, 0.84, 0.84);
    assert!(
        dark_old_br == 0 && dark_new_br > 80,
        "Shape text must move with shape (old={dark_old_br}, new={dark_new_br})"
    );

    // 8. Delete shape -> both shape AND child text lines are cleanly removed!
    mgr.delete_object(&info.doc_id, 0, 0).expect("delete shape");
    assert!(
        mgr.list_page_objects(&info.doc_id, 0).expect("list after del").is_empty(),
        "No objects should remain after deleting shape"
    );
    assert!(
        mgr.extract_page_text(&info.doc_id, 0)
            .expect("extract after del")
            .trim()
            .is_empty(),
        "Child shape text must be deleted with parent shape"
    );
}

#[test]
fn test_signature_widget_ap_renders_via_ffldraw_and_tiles() {
    use lopdf::{Dictionary, Document, Object, Stream, StringFormat};

    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.0, 842.0).expect("blank");
    let base_bytes = mgr.get_raw_bytes(&info.doc_id).expect("snapshot");

    // Inject a /Subtype /Widget /FT /Sig annotation whose visual appearance lives ONLY in /AP /N
    let mut lo_doc = Document::load_mem(&base_bytes).expect("lopdf load");
    let page_id = *lo_doc.get_pages().get(&1).expect("page 1");

    let mut ap_dict = Dictionary::new();
    ap_dict.set(b"Type", Object::Name(b"XObject".to_vec()));
    ap_dict.set(b"Subtype", Object::Name(b"Form".to_vec()));
    ap_dict.set(b"FormType", Object::Integer(1));
    ap_dict.set(
        b"BBox",
        Object::Array(vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(150.0),
            Object::Real(70.0),
        ]),
    );
    let ap_stream = Stream::new(ap_dict, b"0 0.25 0.85 rg 0 0 150 70 re f".to_vec());
    let ap_id = lo_doc.add_object(ap_stream);

    let mut ap_map = Dictionary::new();
    ap_map.set(b"N", Object::Reference(ap_id));

    let mut widget = Dictionary::new();
    widget.set(b"Type", Object::Name(b"Annot".to_vec()));
    widget.set(b"Subtype", Object::Name(b"Widget".to_vec()));
    widget.set(b"FT", Object::Name(b"Sig".to_vec()));
    widget.set(
        b"T",
        Object::String(b"WidgetSigOnlyAP".to_vec(), StringFormat::Literal),
    );
    widget.set(b"P", Object::Reference(page_id));
    widget.set(
        b"Rect",
        Object::Array(vec![
            Object::Real(350.0),
            Object::Real(250.0),
            Object::Real(500.0),
            Object::Real(320.0),
        ]),
    );
    widget.set(b"F", Object::Integer(132));
    widget.set(b"AP", Object::Dictionary(ap_map));
    let widget_id = lo_doc.add_object(widget);

    if let Ok(page_dict) = lo_doc.get_dictionary_mut(page_id) {
        page_dict.set(b"Annots", Object::Array(vec![Object::Reference(widget_id)]));
    }
    let root_id = lo_doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .expect("root");
    let mut acro = Dictionary::new();
    acro.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
    acro.set(b"SigFlags", Object::Integer(3));
    let acro_id = lo_doc.add_object(acro);
    if let Ok(root_dict) = lo_doc.get_dictionary_mut(root_id) {
        root_dict.set(b"AcroForm", Object::Reference(acro_id));
    }

    let mut widget_pdf = Vec::new();
    lo_doc.save_to(&mut widget_pdf).expect("save widget pdf");
    let tmp = std::env::temp_dir().join("rustpdf_widget_ap_ffldraw.pdf");
    std::fs::write(&tmp, &widget_pdf).expect("write tmp");
    let opened = mgr
        .open_pdf(tmp.to_str().unwrap(), None)
        .expect("open widget pdf");

    // 1. Full-page render must draw the blue signature widget via FPDF_FFLDraw
    let full_png = mgr
        .render_page_png(&opened.doc_id, 0, 1.0)
        .expect("render full");
    let img = image::load_from_memory(&full_png).expect("decode full").to_rgb8();
    // PDF [350..500, 250..320] on 595x842 -> UI y = [522..592]
    let mut blue_full = 0usize;
    for y in 525..588 {
        for x in 355..495 {
            let p = img.get_pixel(x, y);
            if p[2] > 170 && p[0] < 50 {
                blue_full += 1;
            }
        }
    }
    assert!(
        blue_full > 4000,
        "Full-page FPDF_FFLDraw must render /AP /N widget appearance (got {blue_full} blue px)"
    );

    // 2. High-DPI zoomed tile covering the widget box must also render via FPDF_FFLDraw
    let tile_png = mgr
        .render_page_tile_png(&opened.doc_id, 0, 1190, 1684, 680, 1020, 360, 200)
        .expect("render tile");
    let timg = image::load_from_memory(&tile_png).expect("decode tile").to_rgb8();
    let mut blue_tile = 0usize;
    for p in timg.pixels() {
        if p[2] > 170 && p[0] < 50 {
            blue_tile += 1;
        }
    }
    assert!(
        blue_tile > 15000,
        "Zoomed viewport tile FPDF_FFLDraw must render /AP /N widget appearance (got {blue_tile} blue px)"
    );

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_verify_multi_format_and_incremental_signatures() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    // 1. Standard adbe.pkcs7.detached self-signed signature
    mgr.sign_pdf(
        &info.doc_id,
        &crate::types::SignPdfReq {
            source: crate::types::SignCertSource::SelfSigned {
                common_name: "RustPDF MultiFormat Signer".to_string(),
            },
            page_index: 0,
            rect: NormRect {
                x: 0.55,
                y: 0.72,
                w: 0.35,
                h: 0.12,
            },
            signer_label: "RustPDF MultiFormat Signer".to_string(),
            reason: "Contract Signoff".to_string(),
            location: "Hanoi".to_string(),
            stamp_png_bytes: None,
        },
    )
    .expect("sign_pdf");

    let sigs = mgr.verify_pdf_signatures(&info.doc_id).expect("verify");
    assert_eq!(sigs.len(), 1);
    let s = &sigs[0];
    assert!(s.byte_range_valid && s.crypto_valid);
    assert!(s.covers_whole_document);
    assert_eq!(s.trust_status, "untrusted");
    assert_eq!(s.signer_cn, "RustPDF MultiFormat Signer");
    assert_eq!(s.issuer_cn, "RustPDF MultiFormat Signer");
    assert!(!s.cert_valid_from.is_empty() && !s.cert_valid_to.is_empty());
    assert_eq!(s.page_index, Some(0));
    assert!(s.norm_rect.is_some());

    // 2. Append incremental update after %%EOF (multi-signature / LTV revision) & test Restore Signed Version
    let signed_bytes = mgr.get_raw_bytes(&info.doc_id).expect("snapshot");
    let mut incremental = signed_bytes.clone();
    incremental.extend_from_slice(b"\n% Incremental update comment\n%%EOF\n");
    let inc_sigs = crate::signing::verify_pdf_signatures(&incremental).expect("verify incremental");
    assert_eq!(inc_sigs.len(), 1);
    assert!(inc_sigs[0].byte_range_valid && inc_sigs[0].crypto_valid);
    assert!(!inc_sigs[0].covers_whole_document);
    assert_eq!(inc_sigs[0].status_detail, "valid_partial_revision");
    let rev_end = inc_sigs[0]
        .signed_revision_end
        .expect("incremental signature must report signed_revision_end");
    let tmp_inc = std::env::temp_dir().join("rustpdf_inc_sig_test.pdf");
    let tmp_restored = std::env::temp_dir().join("rustpdf_restored_sig_test.pdf");
    std::fs::write(&tmp_inc, &incremental).expect("write inc");
    let inc_doc = mgr.open_pdf(tmp_inc.to_str().unwrap(), None).expect("open inc");
    mgr.restore_signed_revision(&inc_doc.doc_id, rev_end, tmp_restored.to_str().unwrap())
        .expect("restore_signed_revision");
    let restored_doc = mgr
        .open_pdf(tmp_restored.to_str().unwrap(), None)
        .expect("open restored");
    let restored_sigs = mgr
        .verify_pdf_signatures(&restored_doc.doc_id)
        .expect("verify restored");
    assert_eq!(restored_sigs.len(), 1);
    assert!(restored_sigs[0].byte_range_valid && restored_sigs[0].crypto_valid);
    assert!(restored_sigs[0].covers_whole_document);
    assert!(restored_sigs[0].signed_revision_end.is_none());
    let _ = std::fs::remove_file(&tmp_inc);
    let _ = std::fs::remove_file(&tmp_restored);

    // 3. Tamper 1 byte inside ByteRange (valid PDF syntax) -> crypto_valid == false, STILL extracts signer & issuer CN
    let mut tampered = signed_bytes.clone();
    if let Some(pos) = tampered.windows(5).position(|w| w == b"Hanoi") {
        tampered[pos + 4] = b'j';
    } else {
        let len = tampered.len();
        tampered[len / 2] ^= 0x01;
    }
    let tamp_sigs = crate::signing::verify_pdf_signatures(&tampered).expect("verify tampered");
    assert_eq!(tamp_sigs.len(), 1);
    assert!(!tamp_sigs[0].crypto_valid);
    assert_eq!(tamp_sigs[0].trust_status, "invalid");
    assert_eq!(tamp_sigs[0].signer_cn, "RustPDF MultiFormat Signer");
    assert_eq!(tamp_sigs[0].issuer_cn, "RustPDF MultiFormat Signer");

    // 4. adbe.pkcs7.sha1 attached CMS signature verification + PDF date formatting
    #[cfg(windows)]
    {
        let blank2 = mgr.create_blank_pdf(595.28, 841.89).expect("blank2");
        let clean2 = mgr.get_raw_bytes(&blank2.doc_id).expect("snap2");
        let sha1_pdf = crate::signing::build_test_pkcs7_sha1_pdf(&clean2, "Legacy SHA1 Signer")
            .expect("build sha1 pdf");
        let sha1_sigs = crate::signing::verify_pdf_signatures(&sha1_pdf).expect("verify sha1");
        assert_eq!(sha1_sigs.len(), 1);
        assert!(
            sha1_sigs[0].byte_range_valid && sha1_sigs[0].crypto_valid,
            "adbe.pkcs7.sha1 must verify validly: {:?}",
            sha1_sigs[0]
        );
        assert_eq!(sha1_sigs[0].sub_filter, "adbe.pkcs7.sha1");
        assert_eq!(sha1_sigs[0].signer_cn, "Legacy SHA1 Signer");
        assert_eq!(sha1_sigs[0].signing_time, "2026-12-10 00:31:01 +07:00");
    }

    // 5. Optional real-world external signed PDF verification via env var (zero hardcoded paths)
    if let Ok(ext_path) = std::env::var("RUSTPDF_TEST_SIGNED_PDF") {
        let ext_doc = mgr.open_pdf(&ext_path, None).expect("open external signed pdf");
        let ext_png = mgr
            .render_page_png(&ext_doc.doc_id, 0, 1.0)
            .expect("render external signed pdf");
        let img = image::load_from_memory(&ext_png).expect("decode").to_rgb8();
        let ext_sigs = mgr
            .verify_pdf_signatures(&ext_doc.doc_id)
            .expect("verify external");
        assert!(!ext_sigs.is_empty(), "Expected >= 1 signature in external PDF");
        let s0 = &ext_sigs[0];
        assert!(!s0.signer_cn.is_empty(), "Expected non-empty signer_cn");
        assert!(!s0.issuer_cn.is_empty(), "Expected non-empty issuer_cn");
        assert!(s0.norm_rect.is_some(), "Expected signature widget norm_rect");
        let nr = s0.norm_rect.unwrap();
        let (w, h) = img.dimensions();
        let x0 = ((nr.x * w as f32).floor() as u32).min(w - 1);
        let x1 = (((nr.x + nr.w) * w as f32).ceil() as u32).min(w);
        let y0 = ((nr.y * h as f32).floor() as u32).min(h - 1);
        let y1 = (((nr.y + nr.h) * h as f32).ceil() as u32).min(h);
        let mut non_white = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = img.get_pixel(x, y);
                if p[0] < 250 || p[1] < 250 || p[2] < 250 {
                    non_white += 1;
                }
            }
        }
        println!(
            "EXTERNAL_SIGNED_PDF_CHECK: non_white_px={non_white}, signer={:?}, issuer={:?}, valid_from={:?}, valid_to={:?}, time={:?}, sub_filter={:?}, page={:?}",
            s0.signer_cn, s0.issuer_cn, s0.cert_valid_from, s0.cert_valid_to, s0.signing_time, s0.sub_filter, s0.page_index
        );
        assert!(
            non_white > 1000,
            "External signed PDF widget must visibly render (got {non_white} non-white px)"
        );
    }
}

#[test]
fn test_inplace_text_color_edit_no_font_bloat_and_preserves_signed_revision() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Payment Request",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        14.0,
        [20, 20, 20, 255],
    )
    .expect("add text");

    // 1. In-place text color edit on unsigned PDF must NOT embed another 900KB+ Windows TTF font!
    let before_color_bytes = mgr.get_raw_bytes(&info.doc_id).expect("before color snap");
    let objs0 = mgr.list_page_objects(&info.doc_id, 0).expect("list objs0");
    let target0 = objs0
        .iter()
        .find(|o| o.text.as_deref().map(|s| s.contains("Payment")).unwrap_or(false))
        .expect("find Payment Request text object");
    let exact_text0 = target0.text.clone().unwrap();
    mgr.replace_text_object(
        &info.doc_id,
        0,
        target0.index,
        &exact_text0,
        "Arial",
        false,
        false,
        14.0,
        [30, 90, 200, 255],
    )
    .expect("in-place color edit");
    let after_color_bytes = mgr.get_raw_bytes(&info.doc_id).expect("after color snap");
    let color_delta = after_color_bytes
        .len()
        .saturating_sub(before_color_bytes.len());
    assert!(
        color_delta < 20_000,
        "In-place color edit must NOT embed a new TTF font (delta was +{color_delta} bytes)"
    );

    // 2. Sign the document, then edit text color -> FPDF_INCREMENTAL preserves exact signed bytes!
    mgr.sign_pdf(
        &info.doc_id,
        &crate::types::SignPdfReq {
            source: crate::types::SignCertSource::SelfSigned {
                common_name: "Color Edit Test Signer".to_string(),
            },
            page_index: 0,
            rect: NormRect {
                x: 0.55,
                y: 0.72,
                w: 0.35,
                h: 0.12,
            },
            signer_label: "Color Edit Test Signer".to_string(),
            reason: "Approved".to_string(),
            location: "Hanoi".to_string(),
            stamp_png_bytes: None,
        },
    )
    .expect("sign_pdf");

    let signed_bytes = mgr.get_raw_bytes(&info.doc_id).expect("signed snap");
    let signed_len = signed_bytes.len();

    let objs = mgr.list_page_objects(&info.doc_id, 0).expect("list objs");
    let target = objs
        .iter()
        .find(|o| o.text.as_deref().map(|s| s.contains("Payment")).unwrap_or(false))
        .expect("find Payment Request text object after sign");
    let exact_text = target.text.clone().unwrap();

    mgr.replace_text_object(
        &info.doc_id,
        0,
        target.index,
        &exact_text,
        "Arial",
        false,
        false,
        14.0,
        [200, 20, 20, 255],
    )
    .expect("replace color on signed doc");

    let edited_bytes = mgr.get_raw_bytes(&info.doc_id).expect("edited snap");
    assert_eq!(
        &edited_bytes[..signed_len],
        &signed_bytes[..],
        "Editing a signed PDF must use FPDF_INCREMENTAL so original signed bytes stay intact"
    );

    // Signature must still be valid for the signed revision and offer signed_revision_end!
    let sigs = mgr.verify_pdf_signatures(&info.doc_id).expect("verify after edit");
    assert_eq!(sigs.len(), 1);
    assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
    assert!(!sigs[0].covers_whole_document);
    assert_eq!(sigs[0].signed_revision_end, Some(signed_len));

    // Restoring signed revision recovers the exact untouched signed PDF
    let tmp_out = std::env::temp_dir().join("rustpdf_restored_after_color_edit.pdf");
    mgr.restore_signed_revision(&info.doc_id, signed_len, tmp_out.to_str().unwrap())
        .expect("restore_signed_revision");
    let restored_bytes = std::fs::read(&tmp_out).expect("read restored");
    assert_eq!(restored_bytes, signed_bytes);
    let _ = std::fs::remove_file(&tmp_out);
}

#[test]
fn test_render_page_bmp_and_tile_bmp_header_and_pixels() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(200.0, 300.0).expect("blank pdf");
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.5,
            h: 0.5,
        },
        [200, 40, 20, 255],
        [0, 0, 0, 255],
        2.0,
    )
    .expect("insert rect");

    let bmp = mgr.render_page_bmp(&info.doc_id, 0, 1.0).expect("render_page_bmp");
    assert!(bmp.len() > 56);
    assert_eq!(&bmp[0..2], b"BM");
    let off_bits = u32::from_le_bytes(bmp[10..14].try_into().unwrap()) as usize;
    assert_eq!(off_bits, 56, "BMP pixel offset must be 8-byte aligned (56)");
    let w = i32::from_le_bytes(bmp[18..22].try_into().unwrap());
    let h = i32::from_le_bytes(bmp[22..26].try_into().unwrap());
    let bpp = u16::from_le_bytes(bmp[28..30].try_into().unwrap());
    assert_eq!(w, 200);
    assert_eq!(h, -300, "BMP must be top-down (negative biHeight)");
    assert_eq!(bpp, 32);
    assert_eq!(bmp.len(), 56 + (200 * 300 * 4));
    // Verify rendered red-ish pixel inside the inserted rectangle (x=40, y=60)
    let off = 56 + ((60 * 200 + 40) * 4);
    let (b, g, r) = (bmp[off], bmp[off + 1], bmp[off + 2]);
    assert!(r > 150 && g < 100 && b < 100, "Expected red pixel, got RGB=({r},{g},{b})");

    let tile = mgr
        .render_page_tile_bmp(&info.doc_id, 0, 400, 600, 40, 60, 120, 120)
        .expect("render_page_tile_bmp");
    assert_eq!(&tile[0..2], b"BM");
    let tw = i32::from_le_bytes(tile[18..22].try_into().unwrap());
    let th = i32::from_le_bytes(tile[22..26].try_into().unwrap());
    assert_eq!(tw, 120);
    assert_eq!(th, -120);
    assert_eq!(tile.len(), 56 + (120 * 120 * 4));

    // What the window receives shows the very same pixels in far fewer bytes
    for raw in [&bmp, &tile] {
        let packed = crate::render::pack_page_bitmap(raw).expect("pack page bitmap");
        assert!(packed.len() * 10 < raw.len(), "{} of {} bytes", packed.len(), raw.len());
        let shown = image::load_from_memory(&packed).expect("decode").to_rgb8();
        assert!(shown
            .pixels()
            .zip(raw[56..].chunks_exact(4))
            .all(|(p, q)| p.0 == [q[2], q[1], q[0]]));
    }
    assert!(crate::render::pack_page_bitmap(b"BM").is_err());
}

#[test]
fn test_thumb_cache_hits_invalidation_and_close_purge() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(200.0, 300.0).expect("blank pdf");
    let t1 = mgr.render_thumbnail_png(&info.doc_id, 0, 240).expect("thumb 1");
    assert!(t1.starts_with(b"\x89PNG"));
    let (cnt1, bytes1) = mgr.thumb_cache_stats();
    assert_eq!(cnt1, 1);
    assert_eq!(bytes1, t1.len());

    // Second call hits cache identically without growing entry count
    let t2 = mgr.render_thumbnail_png(&info.doc_id, 0, 240).expect("thumb 2");
    assert_eq!(t1, t2);
    assert_eq!(mgr.thumb_cache_stats().0, 1);

    // Mutation bumps revision and invalidates cached thumbnails for this doc
    mgr.rotate_pages(&info.doc_id, &[0], 1).expect("rotate");
    assert_eq!(mgr.thumb_cache_stats().0, 0);

    let _t3 = mgr.render_thumbnail_png(&info.doc_id, 0, 240).expect("thumb 3");
    assert_eq!(mgr.thumb_cache_stats().0, 1);

    // Closing document purges all cached thumbnails
    mgr.close_doc(&info.doc_id);
    assert_eq!(mgr.thumb_cache_stats(), (0, 0));
}

#[test]
fn test_chunked_search_across_page_chunks() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 600.0).expect("blank pdf");
    let mut steps = vec![OrganizeStep::ExistingPage {
        page_index: 0,
        rotate_delta: 0,
    }];
    for _ in 1..30 {
        steps.push(OrganizeStep::BlankPage {
            width_pt: 400.0,
            height_pt: 600.0,
        });
    }
    let expanded = mgr.organize_pages(&info.doc_id, &steps).expect("30 pages");
    assert_eq!(expanded.page_count, 30);

    mgr.add_text_object(
        &info.doc_id,
        0,
        "RustPDFChunkAlpha",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("text p0");
    mgr.add_text_object(
        &info.doc_id,
        28,
        "RustPDFChunkAlpha",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("text p28");

    let matches = mgr
        .search_doc(&info.doc_id, "RustPDFChunkAlpha")
        .expect("chunked search");
    assert_eq!(matches.len(), 2, "Must find matches across the 24-page chunk boundary");
    assert_eq!(matches[0].page_index, 0);
    assert_eq!(matches[1].page_index, 28);
}

#[test]
fn test_vietnamese_english_smart_search_diacritics_and_fuzzy_suggestions() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Đề nghị thanh toán tạm ứng hợp đồng xây dựng",
        0.08,
        0.15,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("vi text");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Invoice construction engineering summary report",
        0.08,
        0.30,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("en text");

    // 1. Diacritic-insensitive + case-insensitive Vietnamese search
    let r1 = mgr
        .search_documents_smart(&[info.doc_id.clone()], "de nghi thanh toan", false)
        .expect("vi search");
    assert_eq!(r1.total_matches, 1, "Must match accented Vietnamese with unaccented query");
    assert!(!r1.docs[0].matches[0].rects.is_empty());

    let r2 = mgr
        .search_documents_smart(&[info.doc_id.clone()], "HOP DONG XAY DUNG", false)
        .expect("vi upper search");
    assert_eq!(r2.total_matches, 1, "Must match uppercase unaccented Vietnamese");

    // 2. Transposition typo in Vietnamese -> 0 direct matches, fuzzy suggestion offered instead!
    let r_typo_vi = mgr
        .search_documents_smart(&[info.doc_id.clone()], "thanh taon", false)
        .expect("vi typo search");
    assert_eq!(
        r_typo_vi.total_matches, 0,
        "Fuzzy typo must NOT pollute direct search matches"
    );
    assert!(
        r_typo_vi
            .suggestions
            .iter()
            .any(|s| s.term.to_lowercase().contains("thanh")),
        "Expected 'thanh toán' suggestion, got {:?}",
        r_typo_vi.suggestions
    );

    // 3. Transposition typo in English -> 0 direct matches, 'construction' suggested!
    let r_typo_en = mgr
        .search_documents_smart(&[info.doc_id.clone()], "constrcution", false)
        .expect("en typo search");
    assert_eq!(r_typo_en.total_matches, 0);
    assert!(
        r_typo_en
            .suggestions
            .iter()
            .any(|s| s.term.eq_ignore_ascii_case("construction")),
        "Expected 'construction' suggestion, got {:?}",
        r_typo_en.suggestions
    );
}

/// A cover-like page: coloured band, one huge number, a short line below it.
fn cover_page(mgr: &DocumentManager) -> crate::types::DocInfo {
    let doc = mgr.create_blank_pdf(595.0, 842.0).expect("blank");
    let band = NormRect { x: 0.0, y: 0.0, w: 1.0, h: 0.07 };
    mgr.insert_rect_object(&doc.doc_id, 0, band, [204, 51, 26, 255], [0, 0, 0, 0], 0.0)
        .expect("band");
    for (text, x, y, size) in [("1", 0.3, 0.34, 150.0), ("BAO CAO trang 1", 0.1, 0.56, 30.0)] {
        mgr.add_text_object(&doc.doc_id, 0, text, x, y, "Arial", true, false, size, [0, 0, 0, 255])
            .expect("text");
    }
    doc
}

#[test]
fn test_text_under_a_huge_number_keeps_its_line_and_spaces() {
    let mgr = DocumentManager::new();
    let doc = cover_page(&mgr);
    let text = mgr.extract_page_text(&doc.doc_id, 0).expect("text");
    assert_eq!(text, "1\nBAO CAO trang 1");
}

#[test]
fn test_ocr_reads_a_sparse_cover_page() {
    let mgr = DocumentManager::new();
    let doc = cover_page(&mgr);
    let res = mgr
        .ocr_pages(
            &doc.doc_id,
            &crate::types::OcrPagesReq {
                pages: vec![0],
                lang_tag: Some("vie+eng".into()),
                embed_searchable_layer: false,
            },
        )
        .expect("ocr");
    assert!(res.recognized_text.contains("BAO CAO"), "{:?}", res.recognized_text);
}

/// OCR of a page holding, for every pair of colours, a black line and a line in those colours.
fn ocr_of_coloured_lines(colours: &[([u8; 3], [u8; 3])]) -> String {
    let mgr = DocumentManager::new();
    let doc = mgr.create_blank_pdf(595.0, 842.0).expect("blank");
    let opaque = |c: [u8; 3]| [c[0], c[1], c[2], 255];
    for (i, &(back, ink)) in colours.iter().enumerate() {
        let y = 0.08 + 0.1 * i as f32;
        let rect = NormRect { x: 0.09, y: y + 0.028, w: 0.6, h: 0.03 };
        mgr.insert_rect_object(&doc.doc_id, 0, rect, opaque(back), [0, 0, 0, 0], 0.0)
            .expect("rect");
        for (text, y, ink) in [
            (format!("Normal line number {i} of the report"), y, [0, 0, 0]),
            (format!("Marked sentence number {i} here"), y + 0.033, ink),
        ] {
            mgr.add_text_object(&doc.doc_id, 0, &text, 0.1, y, "Arial", false, false, 13.0, opaque(ink))
                .expect("text");
        }
    }
    let req = crate::types::OcrPagesReq {
        pages: vec![0],
        lang_tag: Some("vie+eng".into()),
        embed_searchable_layer: false,
    };
    mgr.ocr_pages(&doc.doc_id, &req).expect("ocr").recognized_text
}

#[test]
fn test_ocr_reads_highlighted_lines_in_place() {
    const BLACK: [u8; 3] = [0, 0, 0];
    const WHITE: [u8; 3] = [255, 255, 255];
    let text = ocr_of_coloured_lines(&[
        ([255, 255, 0], BLACK),
        ([255, 255, 127], BLACK),
        ([120, 255, 120], BLACK),
        ([255, 150, 200], BLACK),
        ([204, 51, 26], WHITE),
        ([255, 255, 0], [220, 30, 30]),
    ]);
    let mut from = 0;
    for i in 0..6 {
        for line in [format!("Normal line number {i} of the report"), format!("Marked sentence number {i} here")] {
            let at = text[from..].find(&line);
            assert!(at.is_some(), "{line:?} missing or out of place in {text:?}");
            from += at.unwrap() + line.len();
        }
    }
}

#[test]
fn test_ocr_keeps_reading_pale_coloured_text() {
    const WHITE: [u8; 3] = [255, 255, 255];
    let text = ocr_of_coloured_lines(&[
        (WHITE, [255, 165, 0]),
        (WHITE, [230, 180, 0]),
        (WHITE, [255, 120, 120]),
        (WHITE, [0, 190, 210]),
    ]);
    for i in 0..4 {
        assert!(text.contains(&format!("Marked sentence number {i} here")), "line {i} in {text:?}");
    }
}

#[test]
fn test_smart_search_auto_ocr_on_scanned_image_page() {
    let mgr = DocumentManager::new();
    // Create a clean high-contrast PDF, render it to PNG, and embed as an image-only PDF
    let src = mgr.create_blank_pdf(595.28, 841.89).expect("src");
    mgr.add_text_object(
        &src.doc_id,
        0,
        "INVOICE 2026 RUSTPDF",
        0.12,
        0.25,
        "Arial",
        true,
        false,
        36.0,
        [0, 0, 0, 255],
    )
    .expect("add big text");
    let png = mgr.render_page_png(&src.doc_id, 0, 2.0).expect("render png");
    let tmp_img = std::env::temp_dir().join(format!(
        "rustpdf-ocr-search-{}.png",
        std::process::id()
    ));
    std::fs::write(&tmp_img, &png).expect("write png");

    let scan = mgr.create_blank_pdf(595.28, 841.89).expect("scan blank");
    mgr.insert_image_object(
        &scan.doc_id,
        0,
        &tmp_img.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert scan image");
    let _ = std::fs::remove_file(&tmp_img);

    let first = mgr
        .search_documents_smart(&[scan.doc_id.clone()], "INVOICE", true)
        .expect("ocr search 1");
    let langs = mgr.list_ocr_languages().unwrap_or_default();
    if !langs.is_empty() {
        assert_eq!(
            first.total_ocr_pages, 1,
            "First search on scanned page must run OCR once"
        );
        // Second search must hit RAM OCR cache (0 new OCR pages scanned)
        let second = mgr
            .search_documents_smart(&[scan.doc_id.clone()], "RUSTPDF", true)
            .expect("ocr search 2");
        assert_eq!(
            second.total_ocr_pages, 0,
            "Second search must reuse cached OCR words from RAM"
        );
    }
}

#[test]
fn test_smart_search_multi_doc_scope_aggregation() {
    let mgr = DocumentManager::new();
    let d1 = mgr.create_blank_pdf(595.28, 841.89).expect("d1");
    let d2 = mgr.create_blank_pdf(595.28, 841.89).expect("d2");
    mgr.add_text_object(
        &d1.doc_id,
        0,
        "Dự toán xây lắp công trình",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("d1 text");
    mgr.add_text_object(
        &d2.doc_id,
        0,
        "Tổng hợp dự toán thiết bị",
        0.1,
        0.2,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("d2 text");

    let res = mgr
        .search_documents_smart(&[d1.doc_id.clone(), d2.doc_id.clone()], "du toan", false)
        .expect("multi doc search");
    assert_eq!(res.docs.len(), 2);
    assert_eq!(res.docs[0].matches.len(), 1);
    assert_eq!(res.docs[1].matches.len(), 1);
    assert_eq!(res.total_matches, 2);
}

#[test]
fn test_bundled_tesseract_vietnamese_ocr_offline() {
    let mgr = DocumentManager::new();
    let langs = mgr.list_ocr_languages().expect("list_ocr_languages");
    assert!(
        langs.iter().any(|l| l.tag == "vie+eng" && l.is_vietnamese),
        "Bundled Tesseract vie+eng must be available offline, got {:?}",
        langs
    );

    // Rasterize crisp Vietnamese + English text to PNG and embed as image-only PDF
    let src = mgr.create_blank_pdf(560.0, 220.0).expect("src");
    mgr.add_text_object(
        &src.doc_id,
        0,
        "RUSTPDF 2026",
        0.12,
        0.30,
        "Arial",
        true,
        false,
        48.0,
        [0, 0, 0, 255],
    )
    .expect("text");
    let png = mgr.render_page_png(&src.doc_id, 0, 2.0).expect("render");
    let tmp = std::env::temp_dir().join(format!("rustpdf-tess-test-{}.png", std::process::id()));
    std::fs::write(&tmp, &png).expect("write png");

    let scan = mgr.create_blank_pdf(560.0, 220.0).expect("scan");
    mgr.insert_image_object(
        &scan.doc_id,
        0,
        &tmp.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert image");
    let _ = std::fs::remove_file(&tmp);

    let out = mgr
        .ocr_pages(
            &scan.doc_id,
            &crate::types::OcrPagesReq {
                pages: vec![0],
                lang_tag: Some("vie+eng".to_string()),
                embed_searchable_layer: true,
            },
        )
        .expect("bundled tesseract ocr");
    assert_eq!(out.used_lang, "vie+eng");
    assert!(
        out.recognized_text.to_ascii_uppercase().contains("RUSTPDF")
            || out.recognized_text.contains("2026"),
        "Bundled Tesseract must recognize text, got {:?}",
        out.recognized_text
    );
}

#[test]
fn test_extract_nup_and_booklet_open_as_new_unsaved_docs() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    let mut steps = Vec::new();
    for i in 0..4 {
        if i == 0 {
            steps.push(OrganizeStep::ExistingPage {
                page_index: 0,
                rotate_delta: 0,
            });
        } else {
            steps.push(OrganizeStep::BlankPage {
                width_pt: 595.28,
                height_pt: 841.89,
            });
        }
    }
    let four = mgr.organize_pages(&info.doc_id, &steps).expect("4 pages");
    assert_eq!(four.page_count, 4);

    let extracted = mgr
        .extract_pages_to_doc(&info.doc_id, &[0, 2])
        .expect("extract to doc");
    assert_eq!(extracted.page_count, 2);
    assert!(extracted.dirty);
    assert!(extracted.file_path.is_none());

    let nup = mgr
        .build_nup_to_doc(&info.doc_id, 2, 1, 841.89, 595.28, 18.0, 8.0, true)
        .expect("nup to doc");
    assert_eq!(nup.page_count, 2);
    assert!(nup.dirty);
    assert!(nup.file_path.is_none());

    let bk = mgr
        .build_booklet_to_doc(&info.doc_id, 841.89, 595.28, 12.0, true, false)
        .expect("booklet to doc");
    assert_eq!(bk.page_count, 2);
    assert!(bk.dirty);
    assert!(bk.file_path.is_none());
}

#[test]
fn test_reflow_merges_fragmented_vietnamese_syllables_without_spurious_spaces() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    // Place touching shards on the exact same baseline as Word-exported PDFs do
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Ph",
        0.100,
        0.20,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("p1");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "ạm",
        0.128,
        0.20,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("p2");

    let paras = mgr.list_page_paragraphs(&info.doc_id, 0).expect("paras");
    assert_eq!(paras.len(), 1, "Touching fragments must merge into 1 line");
    assert_eq!(
        paras[0].text, "Phạm",
        "Must NOT insert space between touching Vietnamese fragments, got {:?}",
        paras[0].text
    );
    assert_eq!(paras[0].obj_indices.len(), 2);
}

#[test]
fn test_universal_image_decode_formats_and_thumb() {
    let mut src = image::RgbaImage::new(24, 16);
    for (x, y, px) in src.enumerate_pixels_mut() {
        *px = image::Rgba([(x * 10) as u8, (y * 14) as u8, 180, 255]);
    }
    let dyn_img = image::DynamicImage::ImageRgba8(src);

    // 1. Verify PNG, JPEG, WebP, BMP, GIF, TIFF, QOI all decode cleanly via universal decoder
    let formats = [
        ("png", image::ImageFormat::Png),
        ("jpeg", image::ImageFormat::Jpeg),
        ("webp", image::ImageFormat::WebP),
        ("bmp", image::ImageFormat::Bmp),
        ("gif", image::ImageFormat::Gif),
        ("tiff", image::ImageFormat::Tiff),
        ("qoi", image::ImageFormat::Qoi),
    ];
    let mut webp_bytes = Vec::new();
    for (name, fmt) in formats {
        let mut buf = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut buf);
        if fmt == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgb8(dyn_img.to_rgb8())
                .write_to(&mut cursor, fmt)
                .unwrap_or_else(|e| panic!("encode {name}: {e}"));
        } else {
            dyn_img
                .write_to(&mut cursor, fmt)
                .unwrap_or_else(|e| panic!("encode {name}: {e}"));
        }
        let decoded = crate::image_decode::decode_image_to_rgba(&buf)
            .unwrap_or_else(|e| panic!("decode {name}: {e}"));
        assert_eq!(decoded.dimensions(), (24, 16), "format {name} dimensions");
        if name == "webp" {
            webp_bytes = buf;
        }
    }

    // 2. Verify non-PNG/JPEG (WebP) embeds into PDF via append_image_page & thumbnails via read_image_thumb_png
    let dir = std::env::temp_dir().join(format!("rustpdf_imgfmt_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let webp_path = dir.join("sample.webp");
    std::fs::write(&webp_path, &webp_bytes).unwrap();

    let mgr = DocumentManager::new();
    let thumb_png = mgr
        .read_image_thumb_png(&webp_path.to_string_lossy(), 120)
        .expect("read_image_thumb_png webp");
    assert!(thumb_png.starts_with(&[0x89, b'P', b'N', b'G']));

    let doc_info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    let updated = mgr
        .organize_pages(
            &doc_info.doc_id,
            &[
                crate::types::OrganizeStep::ExistingPage {
                    page_index: 0,
                    rotate_delta: 0,
                },
                crate::types::OrganizeStep::ExternalImagePage {
                    path: webp_path.to_string_lossy().to_string(),
                    width_pt: 595.28,
                    height_pt: 841.89,
                    rotate_delta: 0,
                },
            ],
        )
        .expect("append webp image page");
    assert_eq!(updated.page_count, 2);

    // 3. Garbage bytes must fail cleanly with informative error (no panic)
    let err = crate::image_decode::decode_image_to_rgba(b"not-an-image-at-all").unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("AVIF") && msg.contains("WebP"),
        "Expected informative image format error, got: {msg}"
    );
    assert!(!av1oxide::avif::probe(b"not-an-image-at-all"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_page_number_formats_and_six_positions() {
    use crate::document_ops::format_page_number;

    assert_eq!(format_page_number("{n}", 4, 12), "4");
    assert_eq!(format_page_number("{n}/{total}", 4, 12), "4/12");
    assert_eq!(format_page_number("{n:02} / {total:02}", 4, 12), "04 / 12");
    assert_eq!(format_page_number("{n:03}-{total:03}", 4, 12), "004-012");
    assert_eq!(format_page_number("{roman}", 4, 12), "iv");
    assert_eq!(format_page_number("{ROMAN}", 14, 20), "XIV");
    assert_eq!(format_page_number("{alpha}", 1, 10), "a");
    assert_eq!(format_page_number("{ALPHA}", 27, 30), "AA");
    assert_eq!(
        format_page_number("Trang {n} của {total}", 2, 50),
        "Trang 2 của 50"
    );

    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    let mut steps = vec![crate::types::OrganizeStep::ExistingPage {
        page_index: 0,
        rotate_delta: 0,
    }];
    for _ in 0..5 {
        steps.push(crate::types::OrganizeStep::BlankPage {
            width_pt: 595.28,
            height_pt: 841.89,
        });
    }
    let six = mgr.organize_pages(&info.doc_id, &steps).expect("6 pages");
    assert_eq!(six.page_count, 6);

    let cases = [
        (0usize, "top-left", "{ROMAN}", "I"),
        (1, "top-center", "{n:02} / {total:02}", "02 / 06"),
        (2, "top-right", "- {n} -", "- 3 -"),
        (3, "bottom-left", "[{ALPHA}]", "[D]"),
        (4, "bottom-center", "Page {n} of {total}", "Page 5 of 6"),
        (5, "bottom-right", "{roman}", "vi"),
    ];
    for (p_idx, pos, fmt, expected) in cases {
        mgr.apply_page_numbers(
            &info.doc_id,
            &crate::types::PageNumberConfig {
                pages: vec![p_idx],
                position: pos.to_string(),
                start_number: (p_idx + 1) as i32,
                format: fmt.to_string(),
                font_family: "Arial".to_string(),
                font_size: 11.0,
                color_rgba: [30, 30, 30, 255],
                margin_pt: 20.0,
            },
        )
        .unwrap_or_else(|e| panic!("apply_page_numbers {pos}: {e}"));
        let txt = mgr
            .extract_page_text(&info.doc_id, p_idx)
            .expect("extract")
            .replace('\u{00ad}', "-");
        assert!(
            txt.contains(expected),
            "Page {p_idx} ({pos}) expected '{expected}' in '{txt}'"
        );
    }
}

#[test]
fn test_enrich_pdf_metadata_and_outlines_roundtrip() {
    let mgr = DocumentManager::new();
    let d1 = mgr.create_blank_pdf(595.28, 841.89).expect("create blank");
    let two = mgr
        .organize_pages(
            &d1.doc_id,
            &[
                crate::types::OrganizeStep::ExistingPage {
                    page_index: 0,
                    rotate_delta: 0,
                },
                crate::types::OrganizeStep::BlankPage {
                    width_pt: 595.28,
                    height_pt: 841.89,
                },
            ],
        )
        .expect("2 pages");

    mgr.add_text_object(
        &two.doc_id,
        0,
        "Chương 1 Tổng quan",
        0.1,
        0.15,
        "Arial",
        true,
        false,
        18.0,
        [0, 0, 0, 255],
    )
    .expect("p0 heading");
    mgr.add_text_object(
        &two.doc_id,
        1,
        "Mục 1.1 Chi tiết kỹ thuật",
        0.1,
        0.15,
        "Arial",
        true,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("p1 subheading");
    mgr.add_text_object(
        &two.doc_id,
        1,
        "Chương 2 Kết luận",
        0.1,
        0.45,
        "Arial",
        true,
        false,
        18.0,
        [0, 0, 0, 255],
    )
    .expect("p1 heading");

    let snap = mgr.export_session_snapshot(&two.doc_id).expect("snapshot");
    let headings = vec![
        ("Chương 1 Tổng quan".to_string(), 1u8),
        ("Mục 1.1 Chi tiết kỹ thuật".to_string(), 2u8),
        ("Chương 2 Kết luận".to_string(), 1u8),
    ];
    let enriched = crate::enrich_pdf_metadata_and_outlines(
        &snap.bytes,
        "Tài liệu Markdown",
        "RustPDF User",
        "RustPDF Markdown",
        &headings,
    )
    .expect("enrich");

    let opened = mgr
        .open_detached_bytes(enriched, "enriched.pdf".to_string(), None, false, None)
        .expect("reopen enriched");
    let meta = mgr.get_doc_metadata(&opened.doc_id).expect("metadata");
    assert_eq!(meta.title, "Tài liệu Markdown");
    assert_eq!(meta.author, "RustPDF User");
    assert_eq!(meta.creator, "RustPDF Markdown");

    let bms = mgr.get_bookmarks(&opened.doc_id).expect("bookmarks");
    assert_eq!(bms.len(), 2, "Expected 2 top-level bookmarks: {bms:?}");
    assert_eq!(bms[0].title, "Chương 1 Tổng quan");
    assert_eq!(bms[0].page_index, Some(0));
    assert_eq!(bms[0].children.len(), 1);
    assert_eq!(bms[0].children[0].title, "Mục 1.1 Chi tiết kỹ thuật");
    assert_eq!(bms[0].children[0].page_index, Some(1));
    assert_eq!(bms[1].title, "Chương 2 Kết luận");
    assert_eq!(bms[1].page_index, Some(1));
}

#[test]
fn test_compress_space_audit_and_deduplication() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    let mut img = image::RgbImage::new(600, 600);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let v = (((x * 23) ^ (y * 13)) & 0xFF) as u8;
        *px = image::Rgb([v, v.wrapping_mul(5), 255 - v]);
    }
    let dir = std::env::temp_dir().join(format!("rustpdf_dedup_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("dup.png");
    img.save(&img_path).unwrap();

    for (idx, pos) in [(0.05, 0.05), (0.35, 0.05), (0.05, 0.45)].iter().enumerate() {
        let _ = idx;
        mgr.insert_image_object(
            &info.doc_id,
            0,
            &img_path.to_string_lossy(),
            NormRect {
                x: pos.0,
                y: pos.1,
                w: 0.25,
                h: 0.25,
            },
        )
        .expect("insert dup img");
    }

    let audit = mgr.audit_pdf_space(&info.doc_id).expect("audit");
    assert_eq!(audit.image_count, 3);
    assert_eq!(audit.unique_image_count, 1);
    assert!(audit.duplicate_image_bytes > 0);
    assert!(!audit.has_signatures);

    let req = crate::types::CompressPdfReq {
        mode: crate::types::CompressMode::TargetSize {
            target_bytes: audit.total_bytes,
            allow_grayscale: false,
            allow_bilevel_scans: false,
            use_zopfli: false,
        },
        strip_metadata_junk: true,
        deduplicate_streams: true,
        output_path: None,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let res = mgr
        .compress_pdf_advanced(&info.doc_id, &req, &cancel, |_| {})
        .expect("compress dedup");
    assert!(res.duplicates_removed >= 2);
    assert!(res.compressed_bytes < res.original_bytes);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_compress_target_size_hits_budget_and_remains_readable() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    mgr.add_text_object(
        &info.doc_id,
        0,
        "RustPDF Target Size Compression Keeps Text Selectable 2026",
        0.08,
        0.08,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("add text");

    let mut img = image::RgbImage::new(2000, 2000);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let v = (((x * 41) ^ (y * 29)) & 0xFF) as u8;
        *px = image::Rgb([v, (v.wrapping_add(73)), (255 - v)]);
    }
    let dir = std::env::temp_dir().join(format!("rustpdf_tgt_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("huge.png");
    img.save(&img_path).unwrap();

    mgr.insert_image_object(
        &info.doc_id,
        0,
        &img_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.2,
            w: 0.7,
            h: 0.7,
        },
    )
    .expect("insert huge img");

    let orig_audit = mgr.audit_pdf_space(&info.doc_id).expect("audit");
    // Target tightly below half the file size, safely above the embedded Arial font floor + strict margin
    let target_bytes = (orig_audit.estimated_min_bytes + orig_audit.total_bytes / 5)
        .min((orig_audit.total_bytes * 45) / 100)
        .max(orig_audit.fonts_bytes + 220 * 1024);
    let req = crate::types::CompressPdfReq {
        mode: crate::types::CompressMode::TargetSize {
            target_bytes,
            allow_grayscale: false,
            allow_bilevel_scans: false,
            use_zopfli: false,
        },
        strip_metadata_junk: true,
        deduplicate_streams: true,
        output_path: None,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let res = mgr
        .compress_pdf_advanced(&info.doc_id, &req, &cancel, |_| {})
        .expect("target compress");

    assert!(
        res.target_met
            && res.compressed_bytes < target_bytes
            && res.compressed_bytes <= (target_bytes * 96) / 100,
        "Expected target_met strictly under target ({}), got compressed={} note={}",
        target_bytes,
        res.compressed_bytes,
        res.strategy_note
    );

    let rendered_png = mgr
        .render_page_png(&info.doc_id, 0, 1.0)
        .expect("render compressed page");
    assert!(rendered_png.len() > 100);

    let text_map = mgr
        .get_page_text_map(&info.doc_id, 0)
        .expect("extract text map");
    assert!(
        text_map.text.contains("RustPDF Target Size Compression"),
        "Expected text to stay selectable, got: {}",
        text_map.text
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_compress_bilevel_scan_ccitt_g4_polarity_and_ratio() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    let mut img = image::RgbImage::new(1200, 1600);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let is_black = (400..800).contains(&x) && (500..1100).contains(&y);
        let c = if is_black { 12 } else { 252 };
        *px = image::Rgb([c, c, c]);
    }
    let dir = std::env::temp_dir().join(format!("rustpdf_g4_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("scan.png");
    img.save(&img_path).unwrap();

    mgr.insert_image_object(
        &info.doc_id,
        0,
        &img_path.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert scan");

    let orig = mgr.export_session_snapshot(&info.doc_id).unwrap().bytes.len();
    let req = crate::types::CompressPdfReq {
        mode: crate::types::CompressMode::TargetSize {
            target_bytes: (orig / 2).max(16 * 1024),
            allow_grayscale: false,
            allow_bilevel_scans: true,
            use_zopfli: false,
        },
        strip_metadata_junk: true,
        deduplicate_streams: true,
        output_path: None,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let res = mgr
        .compress_pdf_advanced(&info.doc_id, &req, &cancel, |_| {})
        .expect("compress g4");

    assert!(res.compressed_bytes < 50 * 1024, "Expected high G4 ratio, got {}", res.compressed_bytes);

    let png = mgr
        .render_page_png(&info.doc_id, 0, 1.0)
        .expect("render g4 page");
    let dec = image::load_from_memory(&png).expect("decode rendered png").to_rgb8();
    let (rw, rh) = (dec.width(), dec.height());
    let bg_px = dec.get_pixel(rw / 8, rh / 8);
    let fg_px = dec.get_pixel(rw / 2, rh / 2);
    assert!(
        bg_px[0] >= 235 && bg_px[1] >= 235 && bg_px[2] >= 235,
        "Expected white background >= 235, got {:?}",
        bg_px
    );
    assert!(
        fg_px[0] <= 25 && fg_px[1] <= 25 && fg_px[2] <= 25,
        "Expected black foreground <= 25, got {:?}",
        fg_px
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_compress_impossible_target_graceful_fallback() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");

    mgr.add_text_object(
        &info.doc_id,
        0,
        "Vector Text Floor Test",
        0.1,
        0.1,
        "Arial",
        false,
        false,
        16.0,
        [0, 0, 0, 255],
    )
    .expect("add text");

    let req = crate::types::CompressPdfReq {
        mode: crate::types::CompressMode::TargetSize {
            target_bytes: 1500,
            allow_grayscale: true,
            allow_bilevel_scans: true,
            use_zopfli: false,
        },
        strip_metadata_junk: true,
        deduplicate_streams: true,
        output_path: None,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let res = mgr
        .compress_pdf_advanced(&info.doc_id, &req, &cancel, |_| {})
        .expect("graceful fallback");

    assert!(!res.target_met, "1.5KB target should report target_met=false");
    assert!(res.compressed_bytes <= res.original_bytes);
    let png = mgr
        .render_page_png(&info.doc_id, 0, 1.0)
        .expect("render fallback page");
    assert!(!png.is_empty());
    let text = mgr.get_page_text_map(&info.doc_id, 0).expect("text map");
    assert!(text.text.contains("Vector Text Floor Test"));
}

#[test]
fn test_verify_multi_signature_incremental_permitted_vs_tampered() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Original Signed Approval Document",
        0.1,
        0.15,
        "Arial",
        false,
        false,
        14.0,
        [0, 0, 0, 255],
    )
    .expect("add text");

    mgr.sign_pdf(
        &info.doc_id,
        &crate::types::SignPdfReq {
            source: crate::types::SignCertSource::SelfSigned {
                common_name: "Signer One".to_string(),
            },
            page_index: 0,
            rect: NormRect {
                x: 0.1,
                y: 0.72,
                w: 0.35,
                h: 0.12,
            },
            signer_label: "Signer One".to_string(),
            reason: "Initial Approval".to_string(),
            location: "Quang Ninh".to_string(),
            stamp_png_bytes: None,
        },
    )
    .expect("sign 1");

    let signed_one = mgr.get_raw_bytes(&info.doc_id).expect("snap1");

    // (a) Clean 2nd incremental signature -> SIG[0] flagged as permitted subsequent_signatures
    let multi_clean = crate::signing::append_incremental_signature_for_test(
        &signed_one,
        "Signer Two",
        "Signature2",
        false,
    )
    .expect("append 2nd clean sig");

    let sigs_clean = crate::signing::verify_pdf_signatures(&multi_clean).expect("verify clean");
    assert_eq!(sigs_clean.len(), 2);
    assert!(sigs_clean[0].byte_range_valid && sigs_clean[0].crypto_valid);
    assert!(!sigs_clean[0].covers_whole_document);
    assert_eq!(sigs_clean[0].subsequent_changes, "subsequent_signatures");
    assert_eq!(sigs_clean[0].status_detail, "valid_subsequent_signatures");
    assert!(sigs_clean[0].signed_revision_end.is_some());
    assert!(sigs_clean[1].byte_range_valid && sigs_clean[1].crypto_valid);
    assert!(sigs_clean[1].covers_whole_document);
    assert_eq!(sigs_clean[1].subsequent_changes, "none");

    // (b) 2nd incremental signature accompanied by unauthorized page content edit -> content_modified
    let multi_tampered = crate::signing::append_incremental_signature_for_test(
        &signed_one,
        "Signer Two",
        "Signature2",
        true,
    )
    .expect("append 2nd tampered sig");

    let sigs_tampered =
        crate::signing::verify_pdf_signatures(&multi_tampered).expect("verify tampered");
    assert_eq!(sigs_tampered.len(), 2);
    assert!(sigs_tampered[0].byte_range_valid && sigs_tampered[0].crypto_valid);
    assert!(!sigs_tampered[0].covers_whole_document);
    assert_eq!(sigs_tampered[0].subsequent_changes, "content_modified");
    assert_eq!(sigs_tampered[0].status_detail, "valid_content_modified");
    assert!(sigs_tampered[1].covers_whole_document);

    // (c) Optional external real multi-signature PDF check via env var
    if let Ok(path) = std::env::var("RUSTPDF_TEST_SIGNED_PDF") {
        let p = std::path::Path::new(&path);
        if p.exists() {
            let real_bytes = std::fs::read(p).expect("read external signed PDF");
            let real_sigs = crate::signing::verify_pdf_signatures(&real_bytes)
                .expect("verify external signed PDF");
            for (i, s) in real_sigs.iter().enumerate() {
                println!(
                    "REAL_SIG[{}] field={} signer={} trust={} br={} crypto={} whole={} sub={} detail={}",
                    i,
                    s.field_name,
                    s.signer_cn,
                    s.trust_status,
                    s.byte_range_valid,
                    s.crypto_valid,
                    s.covers_whole_document,
                    s.subsequent_changes,
                    s.status_detail
                );
            }
            assert!(real_sigs.len() >= 2, "Expected >= 2 signatures");
            for (i, s) in real_sigs.iter().enumerate() {
                assert!(
                    s.byte_range_valid && s.crypto_valid,
                    "Signature {} failed crypto/ByteRange",
                    i
                );
                if i + 1 < real_sigs.len() {
                    assert_eq!(
                        s.subsequent_changes, "subsequent_signatures",
                        "Signature {} expected subsequent_signatures, got {} ({})",
                        i, s.subsequent_changes, s.status_detail
                    );
                } else {
                    assert!(s.covers_whole_document);
                    assert_eq!(s.subsequent_changes, "none");
                }
            }
        }
    }
}

#[test]
fn transform_object_outside_page_bounds_remains_listed() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(400.0, 600.0).expect("blank pdf");
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        },
        [20, 120, 220, 255],
        [0, 0, 0, 255],
        1.0,
    )
    .expect("insert rect");

    let initial = mgr.list_page_objects(&info.doc_id, 0).expect("initial objs");
    assert_eq!(initial.len(), 1);
    let idx = initial[0].index;

    // Stretch object beyond all four page edges (bleed: x < 0, y < 0, right > 1, bottom > 1)
    mgr.transform_object(&info.doc_id, 0, idx, 0.0, 0.0, 1.5, 1.5, 0.0)
        .expect("bleed scale transform");

    let bled = mgr.list_page_objects(&info.doc_id, 0).expect("bled objs");
    assert_eq!(bled.len(), 1);
    let r = bled[0].norm_rect;
    assert!(r.x < -0.05, "Expected left outside page (< 0), got {}", r.x);
    assert!(r.y < -0.05, "Expected top outside page (< 0), got {}", r.y);
    assert!(
        r.x + r.w > 1.05,
        "Expected right outside page (> 1), got {}",
        r.x + r.w
    );
    assert!(
        r.y + r.h > 1.05,
        "Expected bottom outside page (> 1), got {}",
        r.y + r.h
    );

    // Move object past the right edge (starting completely outside x = 1.05, still within 1.5 pasteboard margin)
    let shift_x = 1.15 - r.x;
    mgr.transform_object(&info.doc_id, 0, bled[0].index, shift_x, 0.0, 1.0, 1.0, 0.0)
        .expect("move past right edge");
    let shifted = mgr
        .list_page_objects(&info.doc_id, 0)
        .expect("shifted objs in pasteboard");
    assert_eq!(
        shifted.len(),
        1,
        "Off-page object inside pasteboard margin must remain listed"
    );
    assert!(
        shifted[0].norm_rect.x > 1.02,
        "Expected x > 1.02, got {}",
        shifted[0].norm_rect.x
    );
}

#[test]
fn test_dynamic_system_font_catalog_and_matcher() {
    let list = crate::fonts::list_available_fonts();
    assert!(
        list.len() > 8,
        "Expected > 8 dynamic system fonts on Windows, got {}",
        list.len()
    );
    assert_eq!(list[0].family, "Arial", "Core fonts must stay first for deterministic fallback");

    let (fam, bold, italic) = crate::fonts::match_system_font(
        "ABCDEF+TimesNewRomanPS-BoldItalicMT",
        None,
        None,
        None,
        None,
    );
    assert!(
        fam.to_ascii_lowercase().contains("times"),
        "Expected Times family, got {}",
        fam
    );
    assert!(bold, "Bold flag should be detected");
    assert!(italic, "Italic flag should be detected");

    let (_fam2, bold2, _italic2) =
        crate::fonts::match_system_font("CustomEmbed", Some("Arial"), Some(700), Some(false), None);
    assert!(bold2, "Font weight >= 600 hint should resolve bold=true");

    let measured = crate::fonts::measure_text_width_pt("Arial", false, false, 12.0, "Hello World");
    assert!(measured.is_some(), "Arial TTF metrics should measure text width directly");
    let w = measured.unwrap();
    assert!(w > 40.0 && w < 100.0, "Unexpected Hello World 12pt width: {}", w);
}

#[test]
fn test_two_column_paragraph_clustering_and_rich_runs_reflow() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");

    // Vertical column separator line down center of page
    mgr.insert_shape_object(
        &info.doc_id,
        0,
        &crate::types::InsertShapeReq {
            kind: "line".to_string(),
            norm_rect: NormRect {
                x: 0.50,
                y: 0.08,
                w: 0.002,
                h: 0.50,
            },
            fill_rgba: [0, 0, 0, 0],
            stroke_rgba: [80, 80, 80, 255],
            stroke_width: 1.5,
            dash_pattern: vec![],
            line_cap: 0,
            line_join: 0,
        },
    )
    .expect("column divider line");

    // Two-column interleaved lines at identical Y positions
    mgr.add_text_object(&info.doc_id, 0, "Cot trai dong 1", 0.08, 0.14, "Arial", false, false, 12.0, [0, 0, 0, 255]).unwrap();
    mgr.add_text_object(&info.doc_id, 0, "Cot phai dong 1", 0.56, 0.14, "Arial", false, false, 12.0, [0, 0, 0, 255]).unwrap();
    mgr.add_text_object(&info.doc_id, 0, "Cot trai dong 2", 0.08, 0.16, "Arial", false, false, 12.0, [0, 0, 0, 255]).unwrap();
    mgr.add_text_object(&info.doc_id, 0, "Cot phai dong 2", 0.56, 0.16, "Arial", false, false, 12.0, [0, 0, 0, 255]).unwrap();

    let paras = mgr.list_page_paragraphs(&info.doc_id, 0).expect("list 2-col paragraphs");
    assert_eq!(paras.len(), 2, "2D clustering must separate left and right columns: {:?}", paras);
    assert!(paras[0].text.contains("Cot trai"));
    assert!(!paras[0].text.contains("Cot phai"));
    assert!(paras[1].text.contains("Cot phai"));

    // Replace left paragraph with mixed rich runs & center alignment
    mgr.replace_paragraph_text(
        &info.doc_id,
        &crate::types::ReplaceParagraphReq {
            page_index: 0,
            obj_indices: paras[0].obj_indices.clone(),
            column_width_pt: 200.0,
            orig_norm_rect: paras[0].norm_rect,
            new_text: "Tieu de noi dung tieng Viet".to_string(),
            font_family: "Arial".to_string(),
            bold: false,
            italic: false,
            font_size: 13.0,
            fill_rgba: [15, 25, 40, 255],
            push_below: false,
            align: Some("center".to_string()),
            line_spacing_pt: None,
            angle_deg: None,
            first_baseline_norm: paras[0].first_baseline_norm,
            runs: Some(vec![
                crate::types::ParagraphRunInput {
                    text: "Tieu de ".to_string(),
                    font_family: "Arial".to_string(),
                    font_size: 13.0,
                    bold: true,
                    italic: false,
                    fill_rgba: [200, 20, 20, 255],
                },
                crate::types::ParagraphRunInput {
                    text: "noi dung tieng Viet".to_string(),
                    font_family: "Arial".to_string(),
                    font_size: 13.0,
                    bold: false,
                    italic: true,
                    fill_rgba: [15, 25, 40, 255],
                },
            ]),
            keep_lines: false,
            wrap: None,
        },
    )
    .expect("replace rich runs paragraph");

    let paras_after = mgr.list_page_paragraphs(&info.doc_id, 0).expect("after rich reflow");
    assert_eq!(paras_after.len(), 2, "Columns must stay separate after edit");
    assert!(paras_after[0].has_mixed_styles, "Mixed bold/color runs must survive roundtrip");
    assert!(paras_after[0].text.contains("Tieu de") && paras_after[0].text.contains("tieng Viet"));
    assert!(paras_after[1].text.contains("Cot phai dong 1") && paras_after[1].text.contains("Cot phai dong 2"));
}

#[test]
fn test_render_page_masked_hides_only_target_text_without_mutating_doc() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");
    mgr.add_text_object(&info.doc_id, 0, "TOP HIDDEN", 0.15, 0.20, "Arial", true, false, 28.0, [0, 0, 0, 255]).unwrap();
    mgr.add_text_object(&info.doc_id, 0, "BOTTOM KEEP", 0.15, 0.55, "Arial", true, false, 28.0, [0, 0, 0, 255]).unwrap();

    let objs = mgr.list_page_objects(&info.doc_id, 0).expect("list objs");
    assert_eq!(objs.len(), 2);
    let top_rect = objs[0].norm_rect;
    let bot_rect = objs[1].norm_rect;

    let count_dark = |bmp: &[u8], nr: NormRect| -> usize {
        let img = image::load_from_memory(bmp).expect("decode bmp").to_rgb8();
        let (w, h) = (img.width() as f32, img.height() as f32);
        let x0 = ((nr.x - 0.01).max(0.0) * w) as u32;
        let y0 = ((nr.y - 0.01).max(0.0) * h) as u32;
        let x1 = (((nr.x + nr.w + 0.01).min(1.0)) * w).ceil() as u32;
        let y1 = (((nr.y + nr.h + 0.01).min(1.0)) * h).ceil() as u32;
        let mut cnt = 0usize;
        for py in y0..y1.min(img.height()) {
            for px in x0..x1.min(img.width()) {
                let p = img.get_pixel(px, py);
                if p[0] < 120 && p[1] < 120 && p[2] < 120 {
                    cnt += 1;
                }
            }
        }
        cnt
    };

    let full = mgr.render_page_bmp(&info.doc_id, 0, 1.0).expect("full bmp");
    assert!(count_dark(&full, top_rect) > 25);
    assert!(count_dark(&full, bot_rect) > 25);

    let masked = mgr
        .render_page_masked_bmp(&info.doc_id, 0, 1.0, &[objs[0].index])
        .expect("masked bmp");
    assert_eq!(count_dark(&masked, top_rect), 0, "Hidden object must not render in masked pass");
    assert!(count_dark(&masked, bot_rect) > 25, "Unmasked object must still render");

    let after = mgr.render_page_bmp(&info.doc_id, 0, 1.0).expect("unmutated full bmp");
    assert!(count_dark(&after, top_rect) > 25, "Masked render must not mutate stored document");
}

#[test]
fn test_transform_objects_batch_align_duplicate_shapes_and_clip_path() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");

    for (kind, y) in [("ellipse", 0.12), ("round_rect", 0.30), ("arrow", 0.50), ("line", 0.65)] {
        mgr.insert_shape_object(
            &info.doc_id,
            0,
            &crate::types::InsertShapeReq {
                kind: kind.to_string(),
                norm_rect: NormRect { x: 0.15 + y * 0.2, y, w: 0.25, h: 0.08 },
                fill_rgba: [255, 255, 255, 0],
                stroke_rgba: [37, 99, 235, 255],
                stroke_width: 2.0,
                dash_pattern: vec![],
                line_cap: 0,
                line_join: 0,
            },
        )
        .expect("insert shape");
    }

    let objs = mgr.list_page_objects(&info.doc_id, 0).expect("list shapes");
    assert_eq!(objs.len(), 4);
    assert!(objs[0].is_stroke_only_path);

    let (_dup_info, new_indices) = mgr
        .duplicate_objects(&info.doc_id, 0, &[0], 0.02, 0.02)
        .expect("duplicate");
    assert_eq!(new_indices.len(), 1);
    assert_eq!(mgr.list_page_objects(&info.doc_id, 0).unwrap().len(), 5);

    mgr.align_objects(&info.doc_id, 0, &[0, 1, 2], "left").expect("align left");
    let aligned = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    let x0 = aligned[0].norm_rect.x;
    assert!((aligned[1].norm_rect.x - x0).abs() < 0.015);
    assert!((aligned[2].norm_rect.x - x0).abs() < 0.015);

    mgr.set_object_style_ext(
        &info.doc_id,
        0,
        &crate::types::ObjectStyleExtReq {
            obj_indices: vec![0],
            fill_rgba: None,
            stroke_rgba: None,
            stroke_width: None,
            opacity: Some(0.5),
            dash_pattern: Some(vec![6.0, 3.0]),
            line_cap: Some(1),
            line_join: Some(2),
            blend_mode: None,
        },
    )
    .expect("style ext");

    let styled = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    assert_eq!(styled[0].dash_pattern, vec![6.0, 3.0]);
    assert_eq!(styled[0].line_cap, 1);
    assert_eq!(styled[0].line_join, 2);
    assert!((styled[0].opacity - 0.5).abs() < 0.05);

    mgr.reorder_object_z_step(&info.doc_id, 0, 0, "forward").expect("reorder forward");
    mgr.transform_objects_batch(&info.doc_id, 0, &[0, 1], 0.05, 0.04, 1.0, 1.0, 15.0, true, false)
        .expect("batch transform");
    let final_objs = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    assert_eq!(final_objs.len(), 5);
}

#[test]
fn test_reorder_z_step_with_shape_text_children() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect { x: 0.1, y: 0.1, w: 0.2, h: 0.1 },
        [255, 0, 0, 255],
        [0, 0, 0, 255],
        1.0,
    )
    .expect("rect 0");
    mgr.insert_rect_object(
        &info.doc_id,
        0,
        NormRect { x: 0.2, y: 0.12, w: 0.2, h: 0.1 },
        [0, 0, 255, 255],
        [0, 0, 0, 255],
        1.0,
    )
    .expect("rect 1");

    // Attach shape text to rect 0 so its child text object is appended AFTER rect 1 in flat order
    mgr.set_shape_text(
        &info.doc_id,
        0,
        0,
        crate::types::ShapeTextSpec {
            text: "First Box".to_string(),
            font_family: "Arial".to_string(),
            font_size: 12.0,
            bold: false,
            italic: false,
            color_rgba: [255, 255, 255, 255],
            h_align: "center".to_string(),
            v_align: "middle".to_string(),
        },
    )
    .expect("set shape text");

    let objs0 = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    assert_eq!(objs0.len(), 2);
    assert_eq!(objs0[0].fill_rgba, [255, 0, 0, 255]);
    assert_eq!(objs0[1].fill_rgba, [0, 0, 255, 255]);

    mgr.reorder_object_z_step(&info.doc_id, 0, objs0[0].index, "forward")
        .expect("forward step");
    let objs1 = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    assert_eq!(objs1.len(), 2);
    assert_eq!(objs1[0].fill_rgba, [0, 0, 255, 255], "Blue rect should now be behind red rect");
    assert_eq!(objs1[1].fill_rgba, [255, 0, 0, 255], "Red rect + child should now be in front");

    mgr.reorder_object_z_step(&info.doc_id, 0, objs1[1].index, "backward")
        .expect("backward step");
    let objs2 = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    assert_eq!(objs2[0].fill_rgba, [255, 0, 0, 255]);
    assert_eq!(objs2[1].fill_rgba, [0, 0, 255, 255]);
}

#[test]
fn test_insert_open_shape_alpha_fallback() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");
    mgr.insert_shape_object(
        &info.doc_id,
        0,
        &crate::types::InsertShapeReq {
            kind: "line".to_string(),
            norm_rect: NormRect { x: 0.2, y: 0.2, w: 0.3, h: 0.1 },
            fill_rgba: [10, 20, 30, 128],
            stroke_rgba: [0, 0, 0, 0],
            stroke_width: 2.0,
            dash_pattern: vec![],
            line_cap: 0,
            line_join: 0,
        },
    )
    .expect("insert line");

    let objs = mgr.list_page_objects(&info.doc_id, 0).unwrap();
    assert_eq!(objs.len(), 1);
    assert_eq!(objs[0].stroke_rgba[..3], [10, 20, 30]);
    assert!(
        (objs[0].opacity - (128.0 / 255.0)).abs() < 0.03,
        "Expected preserved alpha ~0.5 on open-path fill fallback, got {}",
        objs[0].opacity
    );
}

#[test]
fn test_extract_flowing_text_from_real_pdfium_multiline_and_jittered_ocr() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");

    // 1. ALL-CAPS header + mixed-case motto (must remain 2 separate lines)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM",
        0.38,
        0.08,
        "Arial",
        true,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("header");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Độc lập - Tự do - Hạnh phúc",
        0.46,
        0.10,
        "Arial",
        true,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("motto");

    // 2. Wrapped 3-line Vietnamese paragraph (first-line indent 0.16, wraps to 0.10)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Căn cứ Luật Tổ chức chính quyền địa phương ngày 19 tháng 6 năm",
        0.16,
        0.18,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("p1 l1");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "2015; Luật sửa đổi, bổ sung một số điều của Luật Tổ chức Chính phủ và",
        0.10,
        0.20,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("p1 l2");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Luật Tổ chức chính quyền địa phương ngày 22 tháng 11 năm 2019;",
        0.10,
        0.22,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("p1 l3");

    // 3. Second indented paragraph (must start on a new line, its 2 lines joined continuously)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Căn cứ Nghị định số 30/2020/NĐ-CP ngày 05 tháng 3 năm 2020 của",
        0.16,
        0.24,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("p2 l1");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "Chính phủ về công tác văn thư;",
        0.10,
        0.26,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("p2 l2");

    // 4. Bullet list items (must stay on separate lines)
    mgr.add_text_object(
        &info.doc_id,
        0,
        "- Như trên;",
        0.10,
        0.31,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("b1");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "- Lưu: VT.",
        0.10,
        0.33,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("b2");

    // 5. Simulated jittered OCR words on a single visual line (separate text objects with +/- 1.5pt baseline jitter)
    for (word, nx, ny, sz) in [
        ("Văn", 0.10, 0.400, 12.0),
        ("bản", 0.16, 0.402, 11.2),
        ("liên", 0.22, 0.399, 12.5),
        ("mạch", 0.28, 0.401, 11.8),
        ("không", 0.36, 0.400, 12.0),
        ("vỡ", 0.45, 0.402, 11.4),
        ("dòng.", 0.50, 0.400, 12.0),
    ] {
        mgr.add_text_object(
            &info.doc_id,
            0,
            word,
            nx,
            ny,
            "Arial",
            false,
            false,
            sz,
            [0, 0, 0, 255],
        )
        .expect("ocr word");
    }

    let extracted = mgr.extract_page_text(&info.doc_id, 0).expect("extract");
    let lines: Vec<&str> = extracted.lines().collect();

    assert!(
        extracted.contains("CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM\nĐộc lập - Tự do - Hạnh phúc"),
        "Header and motto should remain on separate lines, got:\n{extracted}"
    );
    assert!(
        extracted.contains("Căn cứ Luật Tổ chức chính quyền địa phương ngày 19 tháng 6 năm 2015; Luật sửa đổi, bổ sung một số điều của Luật Tổ chức Chính phủ và Luật Tổ chức chính quyền địa phương ngày 22 tháng 11 năm 2019;"),
        "Wrapped 3-line paragraph must flow continuously without mid-paragraph newlines, got:\n{extracted}"
    );
    assert!(
        extracted.contains("2019;\nCăn cứ Nghị định số 30/2020/NĐ-CP ngày 05 tháng 3 năm 2020 của Chính phủ về công tác văn thư;"),
        "Second indented paragraph must start on a new line and flow continuously, got:\n{extracted}"
    );
    assert!(
        extracted.contains("- Như trên;\n- Lưu: VT."),
        "Bullet items must remain on separate lines, got:\n{extracted}"
    );
    assert!(
        extracted.contains("Văn bản liên mạch không vỡ dòng."),
        "Jittered OCR words on same line must join cleanly without spurious newlines, got:\n{extracted}"
    );
    assert_eq!(
        lines.len(),
        7,
        "Expected exactly 7 logical lines/paragraphs, got {}:\n{extracted}",
        lines.len()
    );
}

#[test]
fn test_extract_flowing_text_preserves_continuity_on_rotated_page() {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).expect("blank A4");
    mgr.rotate_pages(&info.doc_id, &[0], 90).expect("rotate 90");

    mgr.add_text_object(
        &info.doc_id,
        0,
        "Đây là dòng thứ nhất của đoạn văn bản dài trên trang xoay ngang",
        0.10,
        0.20,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("rot l1");
    mgr.add_text_object(
        &info.doc_id,
        0,
        "và tiếp nối liên mạch sang dòng thứ hai không bị ngắt.",
        0.10,
        0.23,
        "Arial",
        false,
        false,
        12.0,
        [0, 0, 0, 255],
    )
    .expect("rot l2");

    let extracted = mgr.extract_page_text(&info.doc_id, 0).expect("extract rot");
    assert_eq!(
        extracted,
        "Đây là dòng thứ nhất của đoạn văn bản dài trên trang xoay ngang và tiếp nối liên mạch sang dòng thứ hai không bị ngắt."
    );
}

#[test]
fn test_redaction_refuses_content_nested_in_a_form_object() {
    let mgr = DocumentManager::new();
    let src = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.add_text_object(
        &src.doc_id, 0, "SECRET_IN_FORM", 0.1, 0.15, "Arial", false, false, 14.0, [0, 0, 0, 255],
    )
    .expect("text");
    // N-up sheets hold every source page as one Form XObject.
    let sheet = mgr
        .build_nup_to_doc(&src.doc_id, 2, 1, 841.89, 595.28, 18.0, 8.0, false)
        .expect("n-up");
    assert!(mgr.extract_page_text(&sheet.doc_id, 0).expect("text").contains("SECRET_IN_FORM"));

    let over_text = NormRect { x: 0.02, y: 0.08, w: 0.35, h: 0.15 };
    let err = mgr
        .apply_redactions(&sheet.doc_id, 0, &[over_text], [0, 0, 0, 255])
        .expect_err("must not claim that nested text was removed");
    assert!(err.to_string().contains("REDACT_NESTED"), "{err}");

    // The form covers this area too, but nothing in it is drawn here.
    let empty_area = NormRect { x: 0.05, y: 0.7, w: 0.2, h: 0.1 };
    mgr.apply_redactions(&sheet.doc_id, 0, &[empty_area], [0, 0, 0, 255])
        .expect("empty part of a form is safe to redact");
}

/// Build a synthetic scanned PDF page with a JPEG image, optional page `/Rotate`, and optional
/// rotated CTM placement (for a landscape image placed on a portrait page).
fn build_scan_pdf_for_redact(
    img: &image::RgbImage,
    media_w: f32,
    media_h: f32,
    rotate: i64,
    cm: [f32; 6],
) -> Vec<u8> {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 90)
        .encode_image(img)
        .unwrap();
    let mut doc = Document::with_version("1.5");
    let mut img_stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => img.width() as i64,
            "Height" => img.height() as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        },
        jpg,
    );
    img_stream.allows_compression = false;
    let img_id = doc.add_object(img_stream);
    let tree = doc.new_object_id();
    let ops = format!(
        "q {} {} {} {} {} {} cm /Im0 Do Q",
        cm[0], cm[1], cm[2], cm[3], cm[4], cm[5]
    );
    let content = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
    let mut page_dict = dictionary! {
        "Type" => "Page",
        "Parent" => tree,
        "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), media_w.into(), media_h.into()],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => img_id },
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

/// Decode a CCITT G4 1-bit `/ImageMask` stream (`BlackIs1: false`) into a 0=ink / 255=white buffer.
fn decode_ccitt_g4_mask(stream: &lopdf::Stream, w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h) as usize);
    fax::decoder::decode_g4(
        stream.content.iter().copied(),
        w as u16,
        Some(h as u16),
        |trans| {
            for c in fax::decoder::pels(trans, w as u16) {
                out.push(match c {
                    fax::Color::Black => 0u8,
                    fax::Color::White => 255u8,
                });
            }
        },
    )
    .expect("CCITT G4 decode");
    assert_eq!(out.len(), (w * h) as usize);
    out
}

#[test]
fn test_page_needs_ocr_true_on_scan_cleaned_page() {
    let mut img = image::RgbImage::from_pixel(1200, 1200, image::Rgb([238, 236, 232]));
    for line in 0..8 {
        let y0 = 150 + line * 90;
        for x in 120..1080 {
            if (x / 30) % 4 == 3 {
                continue;
            }
            for dy in 0..14 {
                img.put_pixel(x, y0 + dy, image::Rgb([30, 30, 35]));
            }
        }
    }
    let pdf = build_scan_pdf_for_redact(&img, 360.0, 360.0, 0, [360.0, 0.0, 0.0, 360.0, 0.0, 0.0]);
    let opts = crate::ScanCleanOptions {
        straighten: false,
        ..Default::default()
    };
    let (cleaned, _, _) =
        crate::scan_clean::clean_scanned_pages(&pdf, &opts, &std::sync::atomic::AtomicBool::new(false), |_, _, _| {})
            .expect("clean_scanned_pages");

    let needs = crate::pdfium_ffi::with_pdfium(|api| {
        let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(api, cleaned, None)?;
        Ok(crate::search::page_needs_ocr(api, &doc, 0, ""))
    })
    .expect("pdfium");
    assert!(needs, "page_needs_ocr must return true on a scan-cleaned Form page");
}

#[test]
fn test_redact_cleaned_scan_page_scrubs_fg_and_bg_and_legacy_form() {
    // 1200x1200 scan: secret black digits + red colour band in top-left, kept digits + red band in bottom-right.
    let (w, h) = (1200u32, 1200u32);
    let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([242, 240, 236]));
    // Secret black digits region: x in [120..420], y in [140..280] (norm x 0.10..0.35, y 0.117..0.233)
    for y in 160..260 {
        for x in 150..390 {
            if (x / 20) % 2 == 0 && (y / 20) % 2 == 0 {
                img.put_pixel(x, y, image::Rgb([25, 25, 30]));
            }
        }
    }
    // Secret red stamp right next to it (inside redaction box): x in [150..390], y in [280..360]
    for y in 280..360 {
        for x in 150..390 {
            img.put_pixel(x, y, image::Rgb([210, 30, 40]));
        }
    }
    // Preserved black text + red stamp in bottom-right: x in [720..1080], y in [780..1060]
    for y in 800..900 {
        for x in 750..1050 {
            if (x / 20) % 2 == 0 && (y / 20) % 2 == 0 {
                img.put_pixel(x, y, image::Rgb([25, 25, 30]));
            }
        }
    }
    for y in 940..1040 {
        for x in 750..1050 {
            img.put_pixel(x, y, image::Rgb([210, 30, 40]));
        }
    }

    let raw_pdf = build_scan_pdf_for_redact(&img, 360.0, 360.0, 0, [360.0, 0.0, 0.0, 360.0, 0.0, 0.0]);
    let opts = crate::ScanCleanOptions {
        straighten: false,
        ..Default::default()
    };
    let (cleaned_modern, _, _) =
        crate::scan_clean::clean_scanned_pages(&raw_pdf, &opts, &std::sync::atomic::AtomicBool::new(false), |_, _, _| {})
            .expect("clean_scanned_pages");

    // Also craft a 1.0.0/1.0.1 legacy Form copy without the private marker key.
    let mut legacy_doc = lopdf::Document::load_mem(&cleaned_modern).unwrap();
    for obj in legacy_doc.objects.values_mut() {
        if let lopdf::Object::Stream(s) = obj {
            s.dict.remove(b"RustPDFScanClean");
        }
    }
    let cleaned_legacy = crate::compress::serialize_lopdf_doc(&mut legacy_doc).unwrap();

    for (label, pdf_bytes) in [("marked_form", cleaned_modern), ("legacy_1_0_form", cleaned_legacy)] {
        let tmp_in = std::env::temp_dir().join(format!("rustpdf_redact_sc_{label}_in.pdf"));
        let tmp_out = std::env::temp_dir().join(format!("rustpdf_redact_sc_{label}_out.pdf"));
        std::fs::write(&tmp_in, &pdf_bytes).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_pdf(tmp_in.to_str().unwrap(), None).expect("open cleaned");
        // Redact box covering x=[0.08..0.38], y=[0.10..0.34] (all secret black + red pixels)
        let redact_rect = NormRect { x: 0.08, y: 0.10, w: 0.30, h: 0.24 };
        mgr.apply_redactions(&info.doc_id, 0, &[redact_rect], [0, 0, 0, 255])
            .unwrap_or_else(|e| panic!("{label}: apply_redactions failed: {e}"));
        mgr.save_doc(&info.doc_id, Some(tmp_out.to_str().unwrap())).expect("save");

        // Re-open with PDFium (valid PDF) and decode EVERY image stream in the saved file with lopdf.
        let reopen = mgr.open_pdf(tmp_out.to_str().unwrap(), None).expect("reopen");
        assert_eq!(reopen.page_count, 1);

        let saved_bytes = std::fs::read(&tmp_out).unwrap();
        let ldoc = lopdf::Document::load_mem(&saved_bytes).unwrap();
        let mut saw_fg = false;
        let mut saw_bg = false;
        for obj in ldoc.objects.values() {
            let lopdf::Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
            let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
            let is_mask = s.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false);
            if is_mask {
                saw_fg = true;
                let mask = decode_ccitt_g4_mask(s, iw, ih);
                // Secret region (norm x=0.12..0.33, y=0.13..0.22) must have ZERO ink
                let mut secret_ink = 0usize;
                for py in ((0.13 * ih as f32) as u32)..((0.22 * ih as f32) as u32) {
                    for px in ((0.12 * iw as f32) as u32)..((0.33 * iw as f32) as u32) {
                        if mask[(py * iw + px) as usize] == 0 {
                            secret_ink += 1;
                        }
                    }
                }
                assert_eq!(secret_ink, 0, "{label}: secret ink survived in Fg stream ({secret_ink})");
                // Outside region (norm x=0.62..0.88, y=0.66..0.76) must still have intact ink
                let mut kept_ink = 0usize;
                for py in ((0.66 * ih as f32) as u32)..((0.76 * ih as f32) as u32) {
                    for px in ((0.62 * iw as f32) as u32)..((0.88 * iw as f32) as u32) {
                        if mask[(py * iw + px) as usize] == 0 {
                            kept_ink += 1;
                        }
                    }
                }
                assert!(kept_ink > 1000, "{label}: outside ink lost in Fg stream ({kept_ink})");
            } else {
                saw_bg = true;
                let cs = crate::compress::resolve_colorspace(&ldoc, &s.dict).expect("bg cs");
                let px = crate::compress::decode_image_stream(&ldoc, s, iw, ih, &cs).expect("bg decode");
                let crate::compress::DecodedPixels::Rgb(rgb) = px else {
                    panic!("{label}: expected RGB Bg");
                };
                // Redacted red band interior must now be black (no red trace)
                let (mut r_sum, mut n) = (0u64, 0u64);
                for py in ((0.24 * ih as f32) as u32)..((0.29 * ih as f32) as u32) {
                    for px in ((0.14 * iw as f32) as u32)..((0.31 * iw as f32) as u32) {
                        r_sum += rgb[((py * iw + px) * 3) as usize] as u64;
                        n += 1;
                    }
                }
                assert!(
                    (r_sum as f32 / n as f32) < 25.0,
                    "{label}: red trace survived in Bg stream (mean R={})",
                    r_sum as f32 / n as f32
                );
                // Outside red band must remain red
                let (mut r_out, mut g_out, mut n_out) = (0u64, 0u64, 0u64);
                for py in ((0.80 * ih as f32) as u32)..((0.85 * ih as f32) as u32) {
                    for px in ((0.65 * iw as f32) as u32)..((0.85 * iw as f32) as u32) {
                        let o = ((py * iw + px) * 3) as usize;
                        r_out += rgb[o] as u64;
                        g_out += rgb[o + 1] as u64;
                        n_out += 1;
                    }
                }
                assert!(
                    (r_out as f32 / n_out as f32) > 160.0 && (g_out as f32 / n_out as f32) < 80.0,
                    "{label}: outside red stamp lost in Bg"
                );
            }
        }
        assert!(saw_fg && saw_bg, "{label}: expected both Fg and Bg streams (fg={saw_fg}, bg={saw_bg})");
        let _ = std::fs::remove_file(&tmp_in);
        let _ = std::fs::remove_file(&tmp_out);
    }
}

#[test]
fn test_redact_cleaned_scan_page_rotated_90_and_landscape_image() {
    // Case A: /Rotate 90 page (MediaBox 360x480 portrait, displayed 480x360 landscape).
    // In unrotated image (1200x1600):
    //   pixel (px=200..400, py=1100..1350) is near bottom-left of unrotated page ->
    //   after 90° CW /Rotate, it appears at TOP-LEFT of the screen:
    //   unrotated norm: ux = 200..400 / 1200 = 0.167..0.333, uy = 1100..1350 / 1600 = 0.6875..0.84375.
    //   Rotated 90 CW UI norm (nx = 1 - uy, ny = ux): nx = 0.156..0.3125, ny = 0.167..0.333.
    let mut img_rot = image::RgbImage::from_pixel(1200, 1600, image::Rgb([240, 238, 234]));
    for y in 1120..1320 {
        for x in 220..380 {
            if (x / 16) % 2 == 0 && (y / 16) % 2 == 0 {
                img_rot.put_pixel(x, y, image::Rgb([25, 25, 30]));
            }
        }
    }
    // Preserved ink at top-right of unrotated image -> bottom-right on rotated screen
    for y in 200..400 {
        for x in 800..1000 {
            if (x / 16) % 2 == 0 && (y / 16) % 2 == 0 {
                img_rot.put_pixel(x, y, image::Rgb([25, 25, 30]));
            }
        }
    }
    let pdf_rot = build_scan_pdf_for_redact(&img_rot, 360.0, 480.0, 90, [360.0, 0.0, 0.0, 480.0, 0.0, 0.0]);
    let opts = crate::ScanCleanOptions {
        straighten: false,
        ..Default::default()
    };
    let (cleaned_rot, _, _) =
        crate::scan_clean::clean_scanned_pages(&pdf_rot, &opts, &std::sync::atomic::AtomicBool::new(false), |_, _, _| {})
            .expect("clean rot90");

    let tmp_rot_in = std::env::temp_dir().join("rustpdf_redact_rot90_in.pdf");
    let tmp_rot_out = std::env::temp_dir().join("rustpdf_redact_rot90_out.pdf");
    std::fs::write(&tmp_rot_in, &cleaned_rot).unwrap();
    let mgr = DocumentManager::new();
    let info = mgr.open_pdf(tmp_rot_in.to_str().unwrap(), None).unwrap();
    let redact_rot = NormRect { x: 0.14, y: 0.14, w: 0.20, h: 0.22 };
    mgr.apply_redactions(&info.doc_id, 0, &[redact_rot], [0, 0, 0, 255])
        .expect("apply_redactions on /Rotate 90 cleaned page");
    mgr.save_doc(&info.doc_id, Some(tmp_rot_out.to_str().unwrap())).unwrap();
    let ldoc = lopdf::Document::load_mem(&std::fs::read(&tmp_rot_out).unwrap()).unwrap();
    let mut checked_rot = false;
    for obj in ldoc.objects.values() {
        let lopdf::Object::Stream(s) = obj else { continue };
        if s.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) {
            checked_rot = true;
            let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
            let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
            let mask = decode_ccitt_g4_mask(s, iw, ih);
            let mut secret_ink = 0usize;
            for py in ((1120.0 / 1600.0 * ih as f32) as u32)..((1320.0 / 1600.0 * ih as f32) as u32) {
                for px in ((220.0 / 1200.0 * iw as f32) as u32)..((380.0 / 1200.0 * iw as f32) as u32) {
                    if mask[(py * iw + px) as usize] == 0 {
                        secret_ink += 1;
                    }
                }
            }
            assert_eq!(secret_ink, 0, "rot90 secret ink remained: {secret_ink}");
            let mut kept_ink = 0usize;
            for py in ((200.0 / 1600.0 * ih as f32) as u32)..((400.0 / 1600.0 * ih as f32) as u32) {
                for px in ((800.0 / 1200.0 * iw as f32) as u32)..((1000.0 / 1200.0 * iw as f32) as u32) {
                    if mask[(py * iw + px) as usize] == 0 {
                        kept_ink += 1;
                    }
                }
            }
            assert!(kept_ink > 1000, "rot90 outside ink lost: {kept_ink}");
        }
    }
    assert!(checked_rot, "rot90 Fg mask missing");
    let _ = std::fs::remove_file(&tmp_rot_in);
    let _ = std::fs::remove_file(&tmp_rot_out);

    // Case B: Landscape image (1600x1200) rotated 90° CCW onto a portrait page (360x480, /Rotate 0)
    // via CTM [0, 480, -360, 0, 360, 0]:
    //   x_pdf = 360 * (1 - v), y_pdf = 480 * u.
    //   Image pixel (px, py) has u = px/1600, v = 1 - py/1200 =>
    //   x_pdf = 360 * (py/1200), y_pdf = 480 * (px/1600) =>
    //   UI norm (top-left): nx = py/1200, ny = 1 - px/1600.
    // Secret ink at px in [1150..1400], py in [150..360] => nx in [0.125..0.30], ny in [0.125..0.281].
    let mut img_land = image::RgbImage::from_pixel(1600, 1200, image::Rgb([240, 238, 234]));
    for y in 160..350 {
        for x in 1180..1380 {
            if (x / 16) % 2 == 0 && (y / 16) % 2 == 0 {
                img_land.put_pixel(x, y, image::Rgb([25, 25, 30]));
            }
        }
    }
    // Preserved ink at px in [200..400], py in [800..1000]
    for y in 800..1000 {
        for x in 200..400 {
            if (x / 16) % 2 == 0 && (y / 16) % 2 == 0 {
                img_land.put_pixel(x, y, image::Rgb([25, 25, 30]));
            }
        }
    }
    let pdf_land =
        build_scan_pdf_for_redact(&img_land, 360.0, 480.0, 0, [0.0, 480.0, -360.0, 0.0, 360.0, 0.0]);
    let (cleaned_land, _, _) =
        crate::scan_clean::clean_scanned_pages(&pdf_land, &opts, &std::sync::atomic::AtomicBool::new(false), |_, _, _| {})
            .expect("clean landscape");

    let tmp_l_in = std::env::temp_dir().join("rustpdf_redact_land_in.pdf");
    let tmp_l_out = std::env::temp_dir().join("rustpdf_redact_land_out.pdf");
    std::fs::write(&tmp_l_in, &cleaned_land).unwrap();
    let info_l = mgr.open_pdf(tmp_l_in.to_str().unwrap(), None).unwrap();
    let redact_l = NormRect { x: 0.10, y: 0.10, w: 0.24, h: 0.20 };
    mgr.apply_redactions(&info_l.doc_id, 0, &[redact_l], [0, 0, 0, 255])
        .expect("apply_redactions on landscape CTM cleaned page");
    mgr.save_doc(&info_l.doc_id, Some(tmp_l_out.to_str().unwrap())).unwrap();
    let ldoc_l = lopdf::Document::load_mem(&std::fs::read(&tmp_l_out).unwrap()).unwrap();
    let mut checked_land = false;
    for obj in ldoc_l.objects.values() {
        let lopdf::Object::Stream(s) = obj else { continue };
        if s.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) {
            checked_land = true;
            let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
            let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
            let mask = decode_ccitt_g4_mask(s, iw, ih);
            let mut secret_ink = 0usize;
            for py in ((160.0 / 1200.0 * ih as f32) as u32)..((350.0 / 1200.0 * ih as f32) as u32) {
                for px in ((1180.0 / 1600.0 * iw as f32) as u32)..((1380.0 / 1600.0 * iw as f32) as u32) {
                    if mask[(py * iw + px) as usize] == 0 {
                        secret_ink += 1;
                    }
                }
            }
            assert_eq!(secret_ink, 0, "landscape CTM secret ink remained: {secret_ink}");
            let mut kept_ink = 0usize;
            for py in ((800.0 / 1200.0 * ih as f32) as u32)..((1000.0 / 1200.0 * ih as f32) as u32) {
                for px in ((200.0 / 1600.0 * iw as f32) as u32)..((400.0 / 1600.0 * iw as f32) as u32) {
                    if mask[(py * iw + px) as usize] == 0 {
                        kept_ink += 1;
                    }
                }
            }
            assert!(kept_ink > 1000, "landscape CTM outside ink lost: {kept_ink}");
        }
    }
    assert!(checked_land, "landscape Fg mask missing");
    let _ = std::fs::remove_file(&tmp_l_in);
    let _ = std::fs::remove_file(&tmp_l_out);
}

#[test]
fn test_extract_rotated_90_and_270_text_blocks_on_unrotated_page() {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let tree = doc.new_object_id();
    // Unrotated A4 portrait page (595 x 842) with:
    // - one horizontal paragraph
    // - one 90° CCW rotated 3-line block (e.g. landscape table / drawing title block)
    // - one 270° CCW (90° CW) rotated 3-line block
    let ops = concat!(
        "BT /F1 12 Tf 1 0 0 1 72 780 Tm (Horizontal heading line) Tj ET\n",
        "BT /F1 12 Tf 0 1 -1 0 120 200 Tm (Rotated ninety first line) Tj ET\n",
        "BT /F1 12 Tf 0 1 -1 0 138 200 Tm (Rotated ninety second line) Tj ET\n",
        "BT /F1 12 Tf 0 1 -1 0 156 200 Tm (Rotated ninety third line) Tj ET\n",
        "BT /F1 12 Tf 0 -1 1 0 480 650 Tm (Rotated two-seventy line one) Tj ET\n",
        "BT /F1 12 Tf 0 -1 1 0 462 650 Tm (Rotated two-seventy line two) Tj ET\n",
        "BT /F1 12 Tf 0 -1 1 0 444 650 Tm (Rotated two-seventy line three) Tj ET\n",
    );
    let content = doc.add_object(Stream::new(Dictionary::new(), ops.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => tree,
        "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font },
        },
    });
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
    let mut pdf_bytes = Vec::new();
    doc.save_to(&mut pdf_bytes).unwrap();

    let tmp = std::env::temp_dir().join("rustpdf_test_rot_90_270.pdf");
    std::fs::write(&tmp, &pdf_bytes).unwrap();
    let mgr = DocumentManager::new();
    let info = mgr.open_pdf(tmp.to_str().unwrap(), None).unwrap();
    let extracted = mgr.extract_page_text(&info.doc_id, 0).unwrap();
    let _ = std::fs::remove_file(&tmp);

    let lines: Vec<&str> = extracted.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    assert!(lines.contains(&"Horizontal heading line"), "missing horizontal line in: {extracted:?}");
    assert!(lines.contains(&"Rotated ninety first line"), "90° line 1 shattered in: {extracted:?}");
    assert!(lines.contains(&"Rotated ninety second line"), "90° line 2 shattered in: {extracted:?}");
    assert!(lines.contains(&"Rotated ninety third line"), "90° line 3 shattered in: {extracted:?}");
    assert!(lines.contains(&"Rotated two-seventy line one"), "270° line 1 shattered in: {extracted:?}");
    assert!(lines.contains(&"Rotated two-seventy line two"), "270° line 2 shattered in: {extracted:?}");
    assert!(lines.contains(&"Rotated two-seventy line three"), "270° line 3 shattered in: {extracted:?}");
}

#[test]
fn test_extract_non_bmp_surrogate_pair_math_symbols() {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    // ToUnicode CMap mapping ASCII bytes x -> U+1D465 (𝑥), y -> U+1D466 (𝑦), E -> U+1F600 (😀)
    let cmap = concat!(
        "/CIDInit /ProcSet findresource begin\n",
        "12 dict begin\n",
        "begincmap\n",
        "/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n",
        "/CMapName /Adobe-Identity-UCS def\n",
        "/CMapType 2 def\n",
        "1 begincodespacerange\n",
        "<00> <FF>\n",
        "endcodespacerange\n",
        "5 beginbfchar\n",
        "<20> <0020>\n",
        "<2B> <002B>\n",
        "<78> <D835DC65>\n",
        "<79> <D835DC66>\n",
        "<45> <D83DDE00>\n",
        "endbfchar\n",
        "endcmap\n",
        "CMapName currentdict /CMap defineresource pop\n",
        "end\n",
        "end\n",
    );
    let tounicode = doc.add_object(Stream::new(Dictionary::new(), cmap.as_bytes().to_vec()));
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "ToUnicode" => tounicode,
    });
    let tree = doc.new_object_id();
    let ops = "BT /F1 16 Tf 72 720 Td (x + y E) Tj ET";
    let content = doc.add_object(Stream::new(Dictionary::new(), ops.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => tree,
        "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font },
        },
    });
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
    let mut pdf_bytes = Vec::new();
    doc.save_to(&mut pdf_bytes).unwrap();

    let tmp = std::env::temp_dir().join("rustpdf_test_non_bmp.pdf");
    std::fs::write(&tmp, &pdf_bytes).unwrap();
    let mgr = DocumentManager::new();
    let info = mgr.open_pdf(tmp.to_str().unwrap(), None).unwrap();
    let tm = mgr.get_page_text_map(&info.doc_id, 0).unwrap();
    let extracted = mgr.extract_page_text(&info.doc_id, 0).unwrap();
    let _ = std::fs::remove_file(&tmp);

    assert_eq!(
        tm.text.chars().count(),
        tm.rects.len(),
        "text char count and rects length must stay equal"
    );
    assert!(extracted.contains("𝑥 + 𝑦"), "non-BMP math symbols lost in extract: {extracted:?}");
    assert!(extracted.contains('😀'), "non-BMP emoji lost in extract: {extracted:?}");
    let x_pos = tm.text.chars().position(|c| c == '𝑥').expect("𝑥 in text map");
    assert!(
        tm.rects[x_pos][2] > 0.001 && tm.rects[x_pos][3] > 0.001,
        "merged surrogate rect for 𝑥 should be non-empty: {:?}",
        tm.rects[x_pos]
    );
}

#[test]
fn test_ocr_layer_tracks_skewed_1_5_deg_line_and_reads_as_one_line() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    let slope = 1.5f32.to_radians().tan(); // sloping downward left-to-right by 1.5°
    let labels = [
        "Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel", "India", "Juliet",
    ];
    let box_h_pt = 14.0f32;
    let box_w_pt = 42.0f32;
    let x_start_pt = 50.0f32;
    let step_pt = 48.0f32; // spans ~480 pt
    let y0_pt = 200.0f32;

    let words: Vec<crate::ocr::OcrWordBox> = labels
        .iter()
        .enumerate()
        .map(|(i, &txt)| {
            let x_pt = x_start_pt + i as f32 * step_pt;
            let cx_pt = x_pt + box_w_pt * 0.5;
            // Inject a single 4.5 pt vertical outlier on word 5 to verify robust slope fitting
            let outlier = if i == 5 { -4.5f32 } else { 0.0 };
            let y_pt = y0_pt + (cx_pt - x_start_pt) * slope + outlier;
            crate::ocr::OcrWordBox {
                text: txt.to_string(),
                norm_rect: NormRect {
                    x: x_pt / page_w,
                    y: y_pt / page_h,
                    w: box_w_pt / page_w,
                    h: box_h_pt / page_h,
                },
            }
        })
        .collect();

    let saved = crate::pdfium_ffi::with_pdfium(|api| {
        let doc = crate::pdfium_ffi::OwnedDoc::new_empty(api)?;
        let p = unsafe { (api.fpdf_page_new)(doc.doc, 0, page_w as f64, page_h as f64) };
        unsafe { (api.fpdf_close_page)(p) };
        let font = crate::draw_font::DrawFont::load(api, doc.doc, "Arial", false, false)?;
        let inserted = crate::ocr::embed_ocr_words_layer(api, &doc, 0, &words, &font)?;
        assert!(inserted);
        doc.save_to_bytes_full()
    })
    .expect("embed skewed OCR layer");

    let (tm, extracted) = crate::pdfium_ffi::with_pdfium(|api| {
        let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved, None)?;
        let tm = crate::render::get_page_text_map(api, &doc, 0)?;
        let extracted = crate::render::extract_page_text(api, &doc, 0)?;
        Ok((tm, extracted))
    })
    .expect("read back skewed OCR");

    // Must read back as a single continuous line containing every word
    assert!(
        !extracted.contains('\n'),
        "skewed OCR line broke into multiple lines: {extracted:?}"
    );
    for lbl in &labels {
        assert!(extracted.contains(lbl), "missing word {lbl} in {extracted:?}");
    }

    // Check vertical deviation of every non-outlier word's embedded box vs its OCR box (<= 1.5 pt)
    let chars: Vec<char> = tm.text.chars().collect();
    for (i, &lbl) in labels.iter().enumerate() {
        if i == 5 {
            continue; // skip injected outlier
        }
        let needle: Vec<char> = lbl.chars().collect();
        let start = chars
            .windows(needle.len())
            .position(|w| w == needle.as_slice())
            .unwrap_or_else(|| panic!("word {lbl} not found in text map {:?}", tm.text));
        let mut cy_sum = 0.0f32;
        let mut cy_cnt = 0usize;
        for ci in start..start + needle.len() {
            let r = tm.rects[ci];
            if r[2] > 0.0001 && r[3] > 0.0001 {
                cy_sum += (r[1] + r[3] * 0.5) * page_h;
                cy_cnt += 1;
            }
        }
        assert!(cy_cnt > 0, "no rects for {lbl}");
        let actual_cy_pt = cy_sum / cy_cnt as f32;
        let expected_cy_pt = (words[i].norm_rect.y + words[i].norm_rect.h * 0.5) * page_h;
        let err_pt = (actual_cy_pt - expected_cy_pt).abs();
        assert!(
            err_pt <= 1.5,
            "word {i} ({lbl}) deviated by {err_pt:.2} pt (actual_cy={actual_cy_pt:.2}, expected_cy={expected_cy_pt:.2})"
        );
    }
}

#[test]
fn test_ocr_layer_straight_line_stays_level_and_continuous() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    let labels = ["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight"];
    let jitter = [0.0f32, 0.4, -0.3, 0.2, -0.4, 0.3, -0.2, 0.1];
    let words: Vec<crate::ocr::OcrWordBox> = labels
        .iter()
        .enumerate()
        .map(|(i, &txt)| crate::ocr::OcrWordBox {
            text: txt.to_string(),
            norm_rect: NormRect {
                x: (60.0 + i as f32 * 56.0) / page_w,
                y: (300.0 + jitter[i]) / page_h,
                w: 44.0 / page_w,
                h: 14.0 / page_h,
            },
        })
        .collect();

    let saved = crate::pdfium_ffi::with_pdfium(|api| {
        let doc = crate::pdfium_ffi::OwnedDoc::new_empty(api)?;
        let p = unsafe { (api.fpdf_page_new)(doc.doc, 0, page_w as f64, page_h as f64) };
        unsafe { (api.fpdf_close_page)(p) };
        let font = crate::draw_font::DrawFont::load(api, doc.doc, "Arial", false, false)?;
        assert!(crate::ocr::embed_ocr_words_layer(api, &doc, 0, &words, &font)?);
        doc.save_to_bytes_full()
    })
    .expect("embed straight OCR layer");

    let (tm, extracted) = crate::pdfium_ffi::with_pdfium(|api| {
        let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved, None)?;
        let tm = crate::render::get_page_text_map(api, &doc, 0)?;
        let extracted = crate::render::extract_page_text(api, &doc, 0)?;
        Ok((tm, extracted))
    })
    .expect("read back straight OCR");

    assert_eq!(extracted, "One Two Three Four Five Six Seven Eight");
    // Straight line should remain level: first and last word centers within 0.5 pt
    let first_r = tm.rects.iter().find(|r| r[2] > 0.0001 && r[3] > 0.0001).unwrap();
    let last_r = tm.rects.iter().rev().find(|r| r[2] > 0.0001 && r[3] > 0.0001).unwrap();
    let dy_pt = ((first_r[1] + first_r[3] * 0.5) - (last_r[1] + last_r[3] * 0.5)).abs() * page_h;
    assert!(dy_pt <= 0.5, "straight OCR line was unexpectedly tilted: dy={dy_pt:.2} pt");
}

#[derive(Clone, Copy, Debug)]
enum ProtKind {
    Aes128User,
    Aes256User,
    OwnerLockedOnly,
}

impl ProtKind {
    const ALL: [ProtKind; 3] = [ProtKind::Aes128User, ProtKind::Aes256User, ProtKind::OwnerLockedOnly];

    fn user_pw(self) -> Option<&'static str> {
        match self {
            ProtKind::Aes128User => Some("UserOpen128"),
            ProtKind::Aes256User => Some("UserOpen256"),
            ProtKind::OwnerLockedOnly => None,
        }
    }

    fn owner_pw(self) -> &'static str {
        match self {
            ProtKind::Aes128User => "OwnerMaster128",
            ProtKind::Aes256User => "OwnerMaster256",
            ProtKind::OwnerLockedOnly => "OwnerOnlySecret",
        }
    }

    fn expected_perms(self) -> lopdf::Permissions {
        match self {
            ProtKind::Aes128User | ProtKind::Aes256User => {
                lopdf::Permissions::PRINTABLE | lopdf::Permissions::COPYABLE
            }
            ProtKind::OwnerLockedOnly => lopdf::Permissions::PRINTABLE,
        }
    }

    fn expected_version(self) -> i64 {
        match self {
            ProtKind::Aes256User => 5,
            ProtKind::Aes128User | ProtKind::OwnerLockedOnly => 4,
        }
    }
}

fn encrypt_for_test(plain: &[u8], kind: ProtKind) -> Vec<u8> {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
    use lopdf::{Document, EncryptionState, EncryptionVersion, Object, StringFormat};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    let mut doc = Document::load_mem(plain).expect("load plain pdf");
    if doc.trailer.get(b"ID").is_err() {
        let id_bytes = vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x01];
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(id_bytes.clone(), StringFormat::Hexadecimal),
                Object::String(id_bytes, StringFormat::Hexadecimal),
            ]),
        );
    }
    let user = kind.user_pw().unwrap_or("");
    let owner = kind.owner_pw();
    let perms = kind.expected_perms();

    let state = match kind {
        ProtKind::Aes256User => {
            doc.version = "2.0".to_string();
            let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
            let file_key = [0x42u8; 32];
            EncryptionState::try_from(EncryptionVersion::V5 {
                encrypt_metadata: true,
                crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                file_encryption_key: &file_key,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: owner,
                user_password: user,
                permissions: perms,
            })
            .expect("V5 EncryptionState")
        }
        ProtKind::Aes128User | ProtKind::OwnerLockedOnly => {
            let cf: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
            EncryptionState::try_from(EncryptionVersion::V4 {
                document: &doc,
                encrypt_metadata: true,
                crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: owner,
                user_password: user,
                permissions: perms,
            })
            .expect("V4 EncryptionState")
        }
    };
    doc.encrypt(&state).expect("encrypt test pdf");
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save encrypted test pdf");
    out
}

fn assert_protection_preserved(bytes: &[u8], kind: ProtKind, op_name: &str) {
    // 1. Inspect raw /Encrypt dictionary without decrypting (or via owner authentication)
    let raw_doc = lopdf::Document::load_mem_with_options(
        bytes,
        lopdf::LoadOptions {
            password: None,
            ..Default::default()
        },
    );
    // Load encrypted doc without decrypting isn't skipped by default for empty user pw;
    // instead check encryption state via load_mem_with_options(user_pw) AND authenticate owner.
    let decrypted = lopdf::Document::load_mem_with_options(
        bytes,
        lopdf::LoadOptions::with_password(kind.user_pw().unwrap_or("")),
    )
    .unwrap_or_else(|e| panic!("{op_name} ({kind:?}): lopdf failed to open with original password: {e}"));
    let state = decrypted
        .encryption_state
        .as_ref()
        .unwrap_or_else(|| panic!("{op_name} ({kind:?}): encryption was silently stripped!"));

    // Verify /Encrypt dict version, permissions, and owner password by re-checking raw or state
    let enc_dict = state.encode().expect("encode encryption state");
    let v = enc_dict.get(b"V").and_then(|o| o.as_i64()).unwrap_or(0);
    assert_eq!(
        v,
        kind.expected_version(),
        "{op_name} ({kind:?}): encryption version changed from {} to {v}",
        kind.expected_version()
    );
    let actual_p = enc_dict.get(b"P").and_then(|o| o.as_i64()).unwrap_or(0) as u64;
    let expected_mask = lopdf::Permissions::all().bits();
    assert_eq!(
        actual_p & expected_mask,
        kind.expected_perms().bits(),
        "{op_name} ({kind:?}): permissions changed! actual_p={:#x}, expected={:#x}",
        actual_p & expected_mask,
        kind.expected_perms().bits()
    );

    // Owner password must still authenticate on the saved bytes (and wrong owner must fail)
    let owner_ok = lopdf::Document::load_mem_with_options(
        bytes,
        lopdf::LoadOptions::with_password(kind.owner_pw()),
    );
    assert!(
        owner_ok.is_ok(),
        "{op_name} ({kind:?}): original owner password no longer opens file: {:?}",
        owner_ok.err()
    );
    if kind.user_pw().is_some() {
        // Without a password, lopdf leaves the document encrypted (does not decrypt); passing
        // empty password explicitly must fail authentication.
        let still_locked = match raw_doc {
            Err(_) => true,
            Ok(ref d) => d.is_encrypted(),
        };
        assert!(
            still_locked,
            "{op_name} ({kind:?}): file with user password decrypted without password in lopdf!"
        );
        let empty_lopdf = lopdf::Document::load_mem_with_options(
            bytes,
            lopdf::LoadOptions::with_password(""),
        );
        assert!(
            empty_lopdf.is_err(),
            "{op_name} ({kind:?}): empty password opened user-password PDF!"
        );
        let wrong_lopdf = lopdf::Document::load_mem_with_options(
            bytes,
            lopdf::LoadOptions::with_password("WrongPassword999"),
        );
        assert!(
            wrong_lopdf.is_err(),
            "{op_name} ({kind:?}): wrong password opened encrypted PDF!"
        );
    } else {
        // Owner-locked-only: verify owner password matches /O via lopdf authenticate_owner_password
        let mut check_doc = decrypted.clone();
        check_doc.encrypt(state).unwrap();
        assert!(
            check_doc.authenticate_owner_password(kind.owner_pw()).is_ok(),
            "{op_name} ({kind:?}): original owner password failed authenticate_owner_password!"
        );
        assert!(
            check_doc.authenticate_owner_password("WrongOwner999").is_err(),
            "{op_name} ({kind:?}): wrong owner password accepted!"
        );
    }

    // 2. Verify PDFium behaviour matches original password requirements
    crate::pdfium_ffi::with_pdfium(|api| {
        if let Some(upw) = kind.user_pw() {
            assert!(
                crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.to_vec(), None).is_err(),
                "{op_name} ({kind:?}): PDFium opened user-password file without password"
            );
            assert!(
                crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.to_vec(), Some("WrongPw")).is_err(),
                "{op_name} ({kind:?}): PDFium opened user-password file with wrong password"
            );
            let ok = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.to_vec(), Some(upw))?;
            assert!(ok.page_count() >= 1);
        } else {
            let ok = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.to_vec(), None)?;
            assert!(ok.page_count() >= 1);
        }
        Ok(())
    })
    .unwrap_or_else(|e| panic!("{op_name} ({kind:?}): PDFium open verification failed: {e}"));
}

fn build_plain_text_and_image_pdf() -> Vec<u8> {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).unwrap();
    mgr.add_text_object(
        &info.doc_id, 0, "SECRET_TEXT KEEP_TEXT", 0.10, 0.15, "Arial", false, false, 14.0, [0, 0, 0, 255],
    )
    .unwrap();
    // Add an annotation so flatten can be tested on it
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::CreateAnnotationReq::Note {
            x: 0.5,
            y: 0.5,
            contents: "Test note".to_string(),
            color_rgba: [255, 220, 0, 255],
        },
    )
    .unwrap();
    // Insert a large compressible image so compress actually shrinks the file
    let mut img = image::RgbImage::from_pixel(600, 600, image::Rgb([220, 225, 235]));
    for y in 100..500 {
        for x in 100..500 {
            img.put_pixel(x, y, image::Rgb([(x % 256) as u8, (y % 256) as u8, 120]));
        }
    }
    let tmp_png = std::env::temp_dir().join(format!("rustpdf_prot_test_img_{}.png", uuid::Uuid::new_v4()));
    img.save(&tmp_png).unwrap();
    mgr.insert_image_object(
        &info.doc_id,
        0,
        tmp_png.to_str().unwrap(),
        NormRect { x: 0.1, y: 0.4, w: 0.4, h: 0.3 },
    )
    .unwrap();
    let _ = std::fs::remove_file(&tmp_png);
    mgr.get_raw_bytes(&info.doc_id).unwrap()
}

fn build_plain_scan_pdf_for_prot() -> Vec<u8> {
    let mut img = image::RgbImage::from_pixel(1200, 1200, image::Rgb([238, 236, 230]));
    for line in 0..8 {
        let y0 = 150 + line * 90;
        for x in 120..1080 {
            if (x / 30) % 4 == 3 {
                continue;
            }
            for dy in 0..14 {
                img.put_pixel(x, y0 + dy, image::Rgb([30, 30, 35]));
            }
        }
    }
    build_scan_pdf_for_redact(&img, 360.0, 360.0, 0, [360.0, 0.0, 0.0, 360.0, 0.0, 0.0])
}

#[test]
fn test_protected_pdfs_all_operations_preserve_encryption_and_permissions() {
    let plain_doc = build_plain_text_and_image_pdf();
    let plain_scan = build_plain_scan_pdf_for_prot();

    for kind in ProtKind::ALL {
        let mgr = DocumentManager::new();
        let enc_doc = encrypt_for_test(&plain_doc, kind);
        let enc_scan = encrypt_for_test(&plain_scan, kind);

        let open_temp = |tag: &str, data: &[u8]| -> (String, std::path::PathBuf) {
            let p = std::env::temp_dir().join(format!("rustpdf_v7_{kind:?}_{tag}.pdf"));
            std::fs::write(&p, data).unwrap();
            let info = mgr
                .open_pdf(p.to_str().unwrap(), kind.user_pw().map(str::to_string))
                .unwrap_or_else(|e| panic!("open {tag} ({kind:?}): {e}"));
            (info.doc_id, p)
        };

        // 1. Scan Clean (detect + preview + clean)
        {
            let (id, p) = open_temp("scan", &enc_scan);
            let detected = mgr.detect_scanned_pages(&id).unwrap_or_else(|e| panic!("detect ({kind:?}): {e}"));
            assert_eq!(detected.len(), 1, "detect_scanned_pages failed on {kind:?}");
            let _ = mgr
                .preview_scan_clean(&id, 0, &crate::ScanCleanOptions { straighten: false, ..Default::default() })
                .unwrap_or_else(|e| panic!("preview ({kind:?}): {e}"));
            let res = mgr
                .clean_scanned_pages(
                    &id,
                    &crate::ScanCleanOptions { straighten: false, ..Default::default() },
                    &std::sync::atomic::AtomicBool::new(false),
                    |_| {},
                )
                .unwrap_or_else(|e| panic!("clean_scanned_pages ({kind:?}): {e}"));
            assert_eq!(res.pages.len(), 1);
            let out_bytes = mgr.get_raw_bytes(&id).unwrap();
            assert_protection_preserved(&out_bytes, kind, "scan_clean");
            let _ = std::fs::remove_file(&p);
        }

        // 2. Set Metadata
        {
            let (id, p) = open_temp("meta", &enc_doc);
            let meta0 = mgr.get_doc_metadata(&id).unwrap();
            assert!(meta0.is_encrypted, "get_doc_metadata must report is_encrypted=true for {kind:?}");
            mgr.set_doc_metadata(
                &id,
                &crate::PdfMetadataUpdate {
                    title: "Protected Title".into(),
                    author: "Protected Author".into(),
                    subject: "Subj".into(),
                    keywords: "kw".into(),
                },
            )
            .unwrap_or_else(|e| panic!("set_doc_metadata ({kind:?}): {e}"));
            let meta1 = mgr.get_doc_metadata(&id).unwrap();
            assert_eq!(meta1.title, "Protected Title");
            assert_eq!(meta1.author, "Protected Author");
            let out_bytes = mgr.get_raw_bytes(&id).unwrap();
            assert_protection_preserved(&out_bytes, kind, "set_doc_metadata");
            let _ = std::fs::remove_file(&p);
        }

        // 3. Space Audit & Compress
        {
            let (id, p) = open_temp("compress", &enc_doc);
            let audit = mgr.audit_pdf_space(&id).unwrap_or_else(|e| panic!("audit ({kind:?}): {e}"));
            assert!(audit.is_encrypted, "audit_pdf_space must report is_encrypted=true for {kind:?}");
            assert!(audit.image_count >= 1, "audit_pdf_space missed images on {kind:?}");
            let cres = mgr
                .compress_pdf(&id, crate::CompressPreset::Strong)
                .unwrap_or_else(|e| panic!("compress_pdf ({kind:?}): {e}"));
            assert!(cres.compressed_bytes <= cres.original_bytes);
            let out_bytes = mgr.get_raw_bytes(&id).unwrap();
            assert_protection_preserved(&out_bytes, kind, "compress_pdf");
            let _ = std::fs::remove_file(&p);
        }

        // 4. Save Doc Variant (standard, flattened, compressed — without overriding password)
        {
            let (id, p) = open_temp("variant", &enc_doc);
            let v_out = std::env::temp_dir().join(format!("rustpdf_v7_{kind:?}_variant_out.pdf"));
            mgr.save_doc_variant(
                &id,
                v_out.to_str().unwrap(),
                true,
                Some(crate::CompressPreset::Balanced),
                None,
            )
            .unwrap_or_else(|e| panic!("save_doc_variant ({kind:?}): {e}"));
            let out_bytes = std::fs::read(&v_out).unwrap();
            assert_protection_preserved(&out_bytes, kind, "save_doc_variant");
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(&v_out);
        }

        // 5. Flatten Annotations
        {
            let (id, p) = open_temp("flatten", &enc_doc);
            mgr.flatten_page_annotations(&id, &[0])
                .unwrap_or_else(|e| panic!("flatten ({kind:?}): {e}"));
            let annots = mgr.list_page_annotations(&id, 0).unwrap();
            assert_eq!(annots.len(), 0, "annotations not flattened on {kind:?}");
            let out_bytes = mgr.get_raw_bytes(&id).unwrap();
            assert_protection_preserved(&out_bytes, kind, "flatten_page_annotations");
            let _ = std::fs::remove_file(&p);
        }

        // 6. Apply Redactions
        {
            let (id, p) = open_temp("redact", &enc_doc);
            mgr.apply_redactions(
                &id,
                0,
                &[NormRect { x: 0.08, y: 0.12, w: 0.40, h: 0.08 }],
                [0, 0, 0, 255],
            )
            .unwrap_or_else(|e| panic!("apply_redactions ({kind:?}): {e}"));
            let txt = mgr.extract_page_text(&id, 0).unwrap();
            assert!(!txt.contains("SECRET_TEXT"), "redaction did not remove text on {kind:?}: {txt:?}");
            let out_bytes = mgr.get_raw_bytes(&id).unwrap();
            assert_protection_preserved(&out_bytes, kind, "apply_redactions");
            let _ = std::fs::remove_file(&p);
        }

        // 7. Rotate page and save
        {
            let (id, p) = open_temp("rotate", &enc_doc);
            let saved_path = std::env::temp_dir().join(format!("rustpdf_v7_{kind:?}_rotated.pdf"));
            mgr.rotate_pages(&id, &[0], 1)
                .unwrap_or_else(|e| panic!("rotate_pages ({kind:?}): {e}"));
            mgr.save_doc(&id, Some(saved_path.to_str().unwrap())).unwrap();
            let out_bytes = std::fs::read(&saved_path).unwrap();
            assert_protection_preserved(&out_bytes, kind, "rotate_and_save");
            let reopened = mgr
                .open_pdf(saved_path.to_str().unwrap(), kind.user_pw().map(str::to_string))
                .unwrap();
            assert_eq!(reopened.pages[0].rotation, 1, "rotation lost on {kind:?}");
            let meta = mgr.get_doc_metadata(&reopened.doc_id).unwrap();
            assert!(meta.is_encrypted, "get_doc_metadata did not report is_encrypted on {kind:?}");
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(&saved_path);
        }
    }
}

#[test]
fn test_protected_refuses_silently_stripping_unpreserved_encryption() {
    let plain = build_plain_text_and_image_pdf();
    let enc = encrypt_for_test(&plain, ProtKind::Aes128User);
    // Wrong password must fail cleanly instead of returning decrypted/unprotected bytes
    let err = crate::security::decrypt_for_edit(&enc, Some("WrongPw"));
    assert!(err.is_err(), "decrypt_for_edit must error when password cannot preserve encryption");
    // Missing password on an encrypted PDF with user password must also error
    let err_none = crate::security::decrypt_for_edit(&enc, None);
    assert!(
        err_none.is_err(),
        "decrypt_for_edit must error rather than silently strip encryption"
    );
}

#[test]
fn test_protected_sign_pdf_preserves_protection_and_valid_signature() {
    let plain_doc = build_plain_text_and_image_pdf();
    for kind in ProtKind::ALL {
        let enc_doc = encrypt_for_test(&plain_doc, kind);
        let p = std::env::temp_dir().join(format!("rustpdf_v7_{kind:?}_sign.pdf"));
        std::fs::write(&p, &enc_doc).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(p.to_str().unwrap(), kind.user_pw().map(str::to_string))
            .unwrap();
        mgr.sign_pdf(
            &info.doc_id,
            &crate::SignPdfReq {
                source: crate::types::SignCertSource::SelfSigned {
                    common_name: "Test Protected Signer".into(),
                },
                page_index: 0,
                rect: NormRect { x: 0.6, y: 0.75, w: 0.3, h: 0.12 },
                signer_label: "Test Protected Signer".into(),
                reason: "Approval".into(),
                location: "VN".into(),
                stamp_png_bytes: None,
            },
        )
        .unwrap_or_else(|e| panic!("sign_pdf ({kind:?}): {e}"));
        let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs.len(), 1, "signature missing on {kind:?}");
        assert!(sigs[0].byte_range_valid, "byte_range_valid=false on {kind:?}: {:?}", sigs[0]);
        assert!(sigs[0].crypto_valid, "crypto_valid=false on {kind:?}: {:?}", sigs[0]);
        let out_bytes = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert_protection_preserved(&out_bytes, kind, "sign_pdf");
        let _ = std::fs::remove_file(&p);
    }
}

/// Build a synthetic 1200x1200 Scan Clean PDF (1 page) with known black ink + red colour blocks
/// at top-left (norm x=0.10..0.35, y=0.10..0.35) and bottom-right (norm x=0.65..0.90, y=0.65..0.90).
fn build_two_corner_scan_clean_pdf() -> Vec<u8> {
    let (w, h) = (1200u32, 1200u32);
    let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([244, 242, 238]));
    for &(x0, y0) in &[(140u32, 140u32), (800u32, 800u32)] {
        // Black grid (goes into Fg)
        for y in y0..(y0 + 140) {
            for x in x0..(x0 + 260) {
                if (x / 20) % 2 == 0 && (y / 20) % 2 == 0 {
                    img.put_pixel(x, y, image::Rgb([20, 20, 25]));
                }
            }
        }
        // Bright red block (goes into Bg)
        for y in (y0 + 150)..(y0 + 260) {
            for x in x0..(x0 + 260) {
                img.put_pixel(x, y, image::Rgb([220, 25, 35]));
            }
        }
    }
    let raw = build_scan_pdf_for_redact(&img, 360.0, 360.0, 0, [360.0, 0.0, 0.0, 360.0, 0.0, 0.0]);
    let opts = crate::ScanCleanOptions {
        straighten: false,
        ..Default::default()
    };
    crate::scan_clean::clean_scanned_pages(
        &raw,
        &opts,
        &std::sync::atomic::AtomicBool::new(false),
        |_, _, _| {},
    )
    .expect("clean_scanned_pages")
    .0
}

/// Count dark ink pixels in a mask stream (`ImageMask`) and strong-red pixels in an RGB stream
/// inside a normalized top-down region `(nx0..nx1, ny0..ny1)`.
fn count_image_region_markers(
    doc: &lopdf::Document,
    stream: &lopdf::Stream,
    nx0: f32,
    ny0: f32,
    nx1: f32,
    ny1: f32,
) -> (usize, usize) {
    let iw = stream.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap_or(0) as u32;
    let ih = stream.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap_or(0) as u32;
    if iw == 0 || ih == 0 {
        return (0, 0);
    }
    let x0 = (nx0 * iw as f32).floor().max(0.0) as u32;
    let x1 = (nx1 * iw as f32).ceil().min(iw as f32) as u32;
    let y0 = (ny0 * ih as f32).floor().max(0.0) as u32;
    let y1 = (ny1 * ih as f32).ceil().min(ih as f32) as u32;

    let is_mask = stream.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false);
    if is_mask {
        let mask = decode_ccitt_g4_mask(stream, iw, ih);
        let mut ink = 0usize;
        for py in y0..y1 {
            for px in x0..x1 {
                if mask[(py * iw + px) as usize] == 0 {
                    ink += 1;
                }
            }
        }
        return (ink, 0);
    }
    let Some(cs) = crate::compress::resolve_colorspace(doc, &stream.dict) else {
        return (0, 0);
    };
    let Some(px) = crate::compress::decode_image_stream(doc, stream, iw, ih, &cs) else {
        return (0, 0);
    };
    match px {
        crate::compress::DecodedPixels::Rgb(rgb) => {
            let mut red = 0usize;
            for py in y0..y1 {
                for px_ in x0..x1 {
                    let o = ((py * iw + px_) * 3) as usize;
                    if rgb[o] > 160 && rgb[o + 1] < 80 && rgb[o + 2] < 80 {
                        red += 1;
                    }
                }
            }
            (0, red)
        }
        crate::compress::DecodedPixels::Gray(g) => {
            let mut dark = 0usize;
            for py in y0..y1 {
                for px_ in x0..x1 {
                    if g[(py * iw + px_) as usize] < 80 {
                        dark += 1;
                    }
                }
            }
            (dark, 0)
        }
    }
}

/// Inspect the `Fg` and `Bg` streams referenced by the first Scan Clean form on `page_num` (1-based).
fn page_scan_clean_form_streams(
    doc: &lopdf::Document,
    page_num: u32,
) -> Vec<(lopdf::ObjectId, Option<lopdf::ObjectId>)> {
    let pages = doc.get_pages();
    let pid = *pages.get(&page_num).expect("page id");
    let xobjs = crate::compress::collect_page_xobjects(doc, pid);
    let mut out = Vec::new();
    for &id in xobjs.values() {
        let Ok(lopdf::Object::Stream(fs)) = doc.get_object(id) else { continue };
        if fs.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Form".as_slice()) {
            continue;
        }
        let res = match fs.dict.get(b"Resources").ok() {
            Some(lopdf::Object::Reference(r)) => doc.get_dictionary(*r).ok(),
            Some(lopdf::Object::Dictionary(d)) => Some(d),
            _ => None,
        };
        let Some(res) = res else { continue };
        let xo = match res.get(b"XObject").ok() {
            Some(lopdf::Object::Reference(r)) => doc.get_dictionary(*r).ok(),
            Some(lopdf::Object::Dictionary(d)) => Some(d),
            _ => None,
        };
        let Some(xo) = xo else { continue };
        if let Ok(fg_id) = xo.get(b"Fg").and_then(|o| o.as_reference()) {
            let bg_id = xo.get(b"Bg").and_then(|o| o.as_reference()).ok();
            out.push((fg_id, bg_id));
        }
    }
    out
}

#[test]
fn test_redact_a1_inherited_and_shared_resources_and_streams_never_leak_or_corrupt() {
    use lopdf::{Dictionary, Document, Object, Stream};
    let single = build_two_corner_scan_clean_pdf();
    let base_doc = Document::load_mem(&single).unwrap();
    let base_pages = base_doc.get_pages();
    let base_p1 = *base_pages.get(&1).unwrap();
    let base_xobjs = crate::compress::collect_page_xobjects(&base_doc, base_p1);
    let (form_name, &form_id) = base_xobjs.iter().next().expect("cleaned form xobj");
    let form_stream = match base_doc.get_object(form_id).unwrap() {
        Object::Stream(s) => s.clone(),
        _ => panic!("expected form stream"),
    };
    let (fg_id, bg_id) = page_scan_clean_form_streams(&base_doc, 1)[0];

    // Helper: construct a 2-page PDF from `base_doc` with 4 different sharing topologies.
    #[derive(Clone, Copy, Debug)]
    enum ShareMode {
        InheritedResourcesFromPages,
        SharedIndirectResourcesDict,
        SharedIndirectXObjectDict,
        SeparateFormsSharingFgBgAndFormRes,
    }
    for mode in [
        ShareMode::InheritedResourcesFromPages,
        ShareMode::SharedIndirectResourcesDict,
        ShareMode::SharedIndirectXObjectDict,
        ShareMode::SeparateFormsSharingFgBgAndFormRes,
    ] {
        let mut doc = base_doc.clone();
        let tree_id = doc
            .get_dictionary(base_p1)
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        let content_op = format!("q 360 0 0 360 0 0 cm /{} Do Q", String::from_utf8_lossy(form_name));
        let c1 = doc.add_object(Stream::new(Dictionary::new(), content_op.as_bytes().to_vec()));
        let c2 = doc.add_object(Stream::new(Dictionary::new(), content_op.as_bytes().to_vec()));

        let mut xobj_dict = Dictionary::new();
        xobj_dict.set(form_name.clone(), Object::Reference(form_id));
        let mut res_dict = Dictionary::new();
        res_dict.set("XObject", Object::Dictionary(xobj_dict.clone()));

        let mut p1_dict = doc.get_dictionary(base_p1).unwrap().clone();
        p1_dict.set("Contents", Object::Reference(c1));
        let mut p2_dict = p1_dict.clone();
        p2_dict.set("Contents", Object::Reference(c2));

        match mode {
            ShareMode::InheritedResourcesFromPages => {
                p1_dict.remove(b"Resources");
                p2_dict.remove(b"Resources");
                doc.get_dictionary_mut(tree_id)
                    .unwrap()
                    .set("Resources", Object::Dictionary(res_dict));
            }
            ShareMode::SharedIndirectResourcesDict => {
                let shared_res = doc.add_object(Object::Dictionary(res_dict));
                p1_dict.set("Resources", Object::Reference(shared_res));
                p2_dict.set("Resources", Object::Reference(shared_res));
            }
            ShareMode::SharedIndirectXObjectDict => {
                let shared_xobj = doc.add_object(Object::Dictionary(xobj_dict));
                let mut r1 = Dictionary::new();
                r1.set("XObject", Object::Reference(shared_xobj));
                let mut r2 = Dictionary::new();
                r2.set("XObject", Object::Reference(shared_xobj));
                p1_dict.set("Resources", Object::Dictionary(r1));
                p2_dict.set("Resources", Object::Dictionary(r2));
            }
            ShareMode::SeparateFormsSharingFgBgAndFormRes => {
                // Two distinct Form XObjects whose indirect /Resources dict AND Fg/Bg streams are shared
                // (reproducing compress_pdf deduplicate_streams).
                let mut f_xobj = Dictionary::new();
                f_xobj.set("Fg", Object::Reference(fg_id));
                if let Some(bid) = bg_id {
                    f_xobj.set("Bg", Object::Reference(bid));
                }
                let mut f_res = Dictionary::new();
                f_res.set("XObject", Object::Dictionary(f_xobj));
                let shared_f_res = doc.add_object(Object::Dictionary(f_res));

                let mut fs1 = form_stream.clone();
                fs1.dict.set("Resources", Object::Reference(shared_f_res));
                let fid1 = doc.add_object(Object::Stream(fs1));

                let mut fs2 = form_stream.clone();
                fs2.dict.set("Resources", Object::Reference(shared_f_res));
                let fid2 = doc.add_object(Object::Stream(fs2));

                let mut x1 = Dictionary::new();
                x1.set(form_name.clone(), Object::Reference(fid1));
                let mut r1 = Dictionary::new();
                r1.set("XObject", Object::Dictionary(x1));
                p1_dict.set("Resources", Object::Dictionary(r1));

                let mut x2 = Dictionary::new();
                x2.set(form_name.clone(), Object::Reference(fid2));
                let mut r2 = Dictionary::new();
                r2.set("XObject", Object::Dictionary(x2));
                p2_dict.set("Resources", Object::Dictionary(r2));
            }
        }

        let p2_id = doc.add_object(Object::Dictionary(p2_dict));
        doc.objects.insert(base_p1, Object::Dictionary(p1_dict));
        let tree = doc.get_dictionary_mut(tree_id).unwrap();
        tree.set(
            "Kids",
            Object::Array(vec![Object::Reference(base_p1), Object::Reference(p2_id)]),
        );
        tree.set("Count", Object::Integer(2));

        let mut in_bytes = Vec::new();
        doc.save_to(&mut in_bytes).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("share_test.pdf", in_bytes).unwrap();
        assert_eq!(info.page_count, 2);

        // Redact ONLY top-left secret corner of page 0.
        let redact_rect = NormRect { x: 0.08, y: 0.08, w: 0.30, h: 0.30 };
        mgr.apply_redactions(&info.doc_id, 0, &[redact_rect], [0, 0, 0, 255])
            .unwrap_or_else(|e| panic!("{mode:?}: apply_redactions failed: {e}"));

        let out_bytes = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let out_doc = Document::load_mem(&out_bytes).unwrap();

        // Page 1 (index 0) Fg & Bg must have ZERO secret ink/red in top-left, while keeping bottom-right.
        let p1_forms = page_scan_clean_form_streams(&out_doc, 1);
        assert_eq!(p1_forms.len(), 1, "{mode:?}: expected 1 form on page 1");
        let (p1_fg, p1_bg) = p1_forms[0];
        let Object::Stream(fg1_s) = out_doc.get_object(p1_fg).unwrap() else { panic!() };
        let (p1_secret_ink, _) = count_image_region_markers(&out_doc, fg1_s, 0.11, 0.11, 0.34, 0.24);
        let (p1_kept_ink, _) = count_image_region_markers(&out_doc, fg1_s, 0.66, 0.66, 0.89, 0.79);
        assert_eq!(p1_secret_ink, 0, "{mode:?}: page 1 Fg still has secret ink ({p1_secret_ink})!");
        assert!(p1_kept_ink > 100, "{mode:?}: page 1 Fg lost kept ink ({p1_kept_ink})");
        if let Some(bid) = p1_bg {
            let Object::Stream(bg1_s) = out_doc.get_object(bid).unwrap() else { panic!() };
            let (_, p1_secret_red) = count_image_region_markers(&out_doc, bg1_s, 0.12, 0.24, 0.33, 0.34);
            let (_, p1_kept_red) = count_image_region_markers(&out_doc, bg1_s, 0.67, 0.79, 0.88, 0.89);
            assert_eq!(p1_secret_red, 0, "{mode:?}: page 1 Bg still has secret red ({p1_secret_red})!");
            assert!(p1_kept_red > 50, "{mode:?}: page 1 Bg lost kept red ({p1_kept_red})");
        }

        // Page 2 (index 1) must be 100% UNTOUCHED (both top-left and bottom-right intact)!
        let p2_forms = page_scan_clean_form_streams(&out_doc, 2);
        assert_eq!(p2_forms.len(), 1, "{mode:?}: expected 1 form on page 2");
        let (p2_fg, p2_bg) = p2_forms[0];
        assert_ne!(p1_fg, p2_fg, "{mode:?}: page 1 and page 2 still share Fg stream!");
        let Object::Stream(fg2_s) = out_doc.get_object(p2_fg).unwrap() else { panic!() };
        let (p2_tl_ink, _) = count_image_region_markers(&out_doc, fg2_s, 0.11, 0.11, 0.34, 0.24);
        assert!(p2_tl_ink > 100, "{mode:?}: page 2 Fg was corrupted by redacting page 1 ({p2_tl_ink})!");
        if let Some(bid) = p2_bg {
            let Object::Stream(bg2_s) = out_doc.get_object(bid).unwrap() else { panic!() };
            let (_, p2_tl_red) = count_image_region_markers(&out_doc, bg2_s, 0.12, 0.24, 0.33, 0.34);
            assert!(p2_tl_red > 50, "{mode:?}: page 2 Bg was corrupted by redacting page 1 ({p2_tl_red})!");
        }
    }
}

#[test]
fn test_redact_a2_same_form_drawn_twice_on_page() {
    use lopdf::{Dictionary, Document, Object, Stream};
    let single = build_two_corner_scan_clean_pdf();
    let base_doc = Document::load_mem(&single).unwrap();
    let p1 = *base_doc.get_pages().get(&1).unwrap();
    let xobjs = crate::compress::collect_page_xobjects(&base_doc, p1);
    let (form_name, _) = xobjs.iter().next().unwrap();
    let fname = String::from_utf8_lossy(form_name).to_string();

    // Draw the exact same Form XObject TWICE on page 1:
    // Left half [0..180, 0..360] (scale 0.5x in x) and Right half [180..360, 0..360].
    let mut doc = base_doc.clone();
    let ops = format!(
        "q 180 0 0 360 0 0 cm /{fname} Do Q q 180 0 0 360 180 0 cm /{fname} Do Q"
    );
    let cid = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
    doc.get_dictionary_mut(p1).unwrap().set("Contents", Object::Reference(cid));
    let mut in_bytes = Vec::new();
    doc.save_to(&mut in_bytes).unwrap();

    // Case A: redact ONLY the left drawing's top-left corner -> because `/Contents` is never
    // rewritten (Group B.1), both draws share the isolated page copy of the Form; top-left is
    // scrubbed on the shared copy while bottom-right remains intact, and `/Contents` is untouched.
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("twice_a.pdf", in_bytes.clone()).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect { x: 0.04, y: 0.08, w: 0.15, h: 0.30 }],
            [0, 0, 0, 255],
        )
        .expect("apply_redactions twice_a");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        let forms = page_scan_clean_form_streams(&ldoc, 1);
        assert_eq!(forms.len(), 1, "shared form clone is reused without rewriting /Contents");
        let Object::Stream(s) = ldoc.get_object(forms[0].0).unwrap() else { panic!() };
        let (tl, _) = count_image_region_markers(&ldoc, s, 0.11, 0.11, 0.34, 0.24);
        let (br, _) = count_image_region_markers(&ldoc, s, 0.66, 0.66, 0.89, 0.79);
        assert_eq!(tl, 0, "top-left secret must be scrubbed");
        assert!(br > 100, "bottom-right outside redaction must remain intact");
    }

    // Case B: redact top-left of left draw AND bottom-right of right draw -> BOTH regions are
    // merged and scrubbed onto the shared page clone, and NO unredacted Fg stream survives anywhere!
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("twice_b.pdf", in_bytes).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[
                NormRect { x: 0.04, y: 0.08, w: 0.15, h: 0.30 },
                NormRect { x: 0.81, y: 0.64, w: 0.16, h: 0.30 },
            ],
            [0, 0, 0, 255],
        )
        .expect("apply_redactions twice_b");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        let mut scrubbed_shared = 0;
        for obj in ldoc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            if !s.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) {
                continue;
            }
            let (tl, _) = count_image_region_markers(&ldoc, s, 0.11, 0.11, 0.34, 0.24);
            let (br, _) = count_image_region_markers(&ldoc, s, 0.66, 0.66, 0.89, 0.79);
            assert_eq!(
                (tl, br),
                (0, 0),
                "orphan or unredacted Fg stream survived with unredacted corner (tl={tl}, br={br})!"
            );
            scrubbed_shared += 1;
        }
        assert_eq!(
            scrubbed_shared, 1,
            "both draw regions must be merged onto a single scrubbed clone with no orphans"
        );
    }
}

#[test]
fn test_redact_a3_same_ctm_unrelated_form_rejected_and_non_identity_form_matrix() {
    use lopdf::{Dictionary, Document, Object, Stream};
    let single = build_two_corner_scan_clean_pdf();

    // 3a: Unrelated Form XObject (containing 1 image) drawn at the EXACT SAME CTM as Scan Clean Form
    // MUST still be rejected with REDACT_NESTED and leave the document untouched.
    {
        let mut doc = Document::load_mem(&single).unwrap();
        let p1 = *doc.get_pages().get(&1).unwrap();
        let xobjs = crate::compress::collect_page_xobjects(&doc, p1);
        let (sc_name, &sc_id) = xobjs.iter().next().unwrap();
        let sc_name_s = String::from_utf8_lossy(sc_name).to_string();

        // Build an unrelated Form XObject containing 1 secret RGB image (NOT a Scan Clean form).
        let mut secret_img_dict = Dictionary::new();
        secret_img_dict.set("Type", "XObject");
        secret_img_dict.set("Subtype", "Image");
        secret_img_dict.set("Width", 8i64);
        secret_img_dict.set("Height", 8i64);
        secret_img_dict.set("ColorSpace", "DeviceRGB");
        secret_img_dict.set("BitsPerComponent", 8i64);
        let mut rgb = Vec::with_capacity(8 * 8 * 3);
        for _ in 0..64 {
            rgb.extend_from_slice(&[250, 10, 10]);
        }
        let sec_img_id = doc.add_object(Stream::new(secret_img_dict, rgb));

        let mut sec_xobj = Dictionary::new();
        sec_xobj.set("SecretPic", Object::Reference(sec_img_id));
        let mut sec_res = Dictionary::new();
        sec_res.set("XObject", Object::Dictionary(sec_xobj));
        let mut sec_form_dict = Dictionary::new();
        sec_form_dict.set("Type", "XObject");
        sec_form_dict.set("Subtype", "Form");
        sec_form_dict.set("BBox", vec![0.into(), 0.into(), 1.into(), 1.into()]);
        sec_form_dict.set("Resources", Object::Dictionary(sec_res));
        let sec_form_id = doc.add_object(Stream::new(sec_form_dict, b"q 1 0 0 1 0 0 cm /SecretPic Do Q".to_vec()));

        // Put both Scan Clean Form and SecretForm at IDENTICAL page CTM `[360 0 0 360 0 0]`.
        let mut new_xo = Dictionary::new();
        new_xo.set(sc_name.clone(), Object::Reference(sc_id));
        new_xo.set("OtherForm", Object::Reference(sec_form_id));
        let mut new_res = Dictionary::new();
        new_res.set("XObject", Object::Dictionary(new_xo));
        let ops = format!("q 360 0 0 360 0 0 cm /{sc_name_s} Do /OtherForm Do Q");
        let cid = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
        let pdict = doc.get_dictionary_mut(p1).unwrap();
        pdict.set("Resources", Object::Dictionary(new_res));
        pdict.set("Contents", Object::Reference(cid));

        let mut in_bytes = Vec::new();
        doc.save_to(&mut in_bytes).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("same_ctm.pdf", in_bytes.clone()).unwrap();
        let res = mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect { x: 0.08, y: 0.08, w: 0.30, h: 0.30 }],
            [0, 0, 0, 255],
        );
        assert!(
            res.is_err(),
            "unrelated Form XObject at same CTM as Scan Clean Form must be rejected, not silently covered!"
        );
        assert!(
            res.unwrap_err().to_string().contains("REDACT_NESTED"),
            "expected REDACT_NESTED error"
        );
        assert_eq!(mgr.get_raw_bytes(&info.doc_id).unwrap(), in_bytes, "document must stay untouched on error");
    }

    // 3b: Scan Clean Form with non-identity /Matrix `[0.5 0 0 0.5 0.25 0.25]` must still redact accurately.
    {
        let mut doc = Document::load_mem(&single).unwrap();
        let p1 = *doc.get_pages().get(&1).unwrap();
        let xobjs = crate::compress::collect_page_xobjects(&doc, p1);
        let (sc_name, &sc_id) = xobjs.iter().next().unwrap();
        let sc_name_s = String::from_utf8_lossy(sc_name).to_string();
        if let Ok(Object::Stream(ref mut fs)) = doc.get_object_mut(sc_id) {
            fs.dict.set(
                "Matrix",
                Object::Array(vec![
                    Object::Real(0.5),
                    Object::Real(0.0),
                    Object::Real(0.0),
                    Object::Real(0.5),
                    Object::Real(0.25),
                    Object::Real(0.25),
                ]),
            );
        }
        let ops = format!("q 360 0 0 360 0 0 cm /{sc_name_s} Do Q");
        let cid = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
        doc.get_dictionary_mut(p1).unwrap().set("Contents", Object::Reference(cid));

        let mut in_bytes = Vec::new();
        doc.save_to(&mut in_bytes).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("non_id_mat.pdf", in_bytes).unwrap();
        // Form occupies page norm [0.25..0.75, 0.25..0.75]; its top-left secret corner [0.10..0.35] maps to [0.30..0.425].
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect { x: 0.28, y: 0.28, w: 0.18, h: 0.18 }],
            [0, 0, 0, 255],
        )
        .expect("apply_redactions on Scan Clean Form with non-identity /Matrix");

        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        // Verify temporary scrub identity nonce mark was stripped before saving.
        for obj in ldoc.objects.values() {
            if let Object::Stream(s) = obj {
                let raw = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                assert!(
                    !raw.windows(8).any(|w| w == b"RpScrub_"),
                    "temporary RpScrub_ mark tag leaked into saved PDF stream!"
                );
            }
        }
        for obj in ldoc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) {
                let (tl, _) = count_image_region_markers(&ldoc, s, 0.11, 0.11, 0.34, 0.24);
                let (br, _) = count_image_region_markers(&ldoc, s, 0.66, 0.66, 0.89, 0.79);
                assert_eq!(tl, 0, "non-identity /Matrix form Fg secret corner not scrubbed ({tl})");
                assert!(br > 100, "non-identity /Matrix form Fg outside ink lost ({br})");
            }
        }
    }
}

#[test]
fn test_redact_a4_a5_a6_a8_top_level_images_transforms_smask_cmyk_imagemask_rotate_and_overflow() {
    use lopdf::{Dictionary, Document, Object, Stream};

    // Helper: create a 1-page 360x360 PDF with a single top-level image stream placed via `ctm` and optional `/Rotate`.
    let make_img_pdf = |img_stream: Stream, extra_objs: Vec<(&str, Stream)>, ctm: [f32; 6], rotate: i64| -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let mut stream = img_stream;
        for (key, extra) in extra_objs {
            let eid = doc.add_object(Object::Stream(extra));
            stream.dict.set(key, Object::Reference(eid));
        }
        let img_id = doc.add_object(Object::Stream(stream));
        let ops = format!(
            "q {} {} {} {} {} {} cm /Im0 Do Q",
            ctm[0], ctm[1], ctm[2], ctm[3], ctm[4], ctm[5]
        );
        let cid = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
        let mut xo = Dictionary::new();
        xo.set("Im0", Object::Reference(img_id));
        let mut res = Dictionary::new();
        res.set("XObject", Object::Dictionary(xo));
        let tree_id = doc.new_object_id();
        let mut pdict = Dictionary::new();
        pdict.set("Type", "Page");
        pdict.set("Parent", Object::Reference(tree_id));
        pdict.set("MediaBox", vec![0.into(), 0.into(), 360.into(), 360.into()]);
        if rotate != 0 {
            pdict.set("Rotate", rotate);
        }
        pdict.set("Resources", Object::Dictionary(res));
        pdict.set("Contents", Object::Reference(cid));
        let pid = doc.add_object(Object::Dictionary(pdict));
        let mut pages = Dictionary::new();
        pages.set("Type", "Pages");
        pages.set("Kids", vec![Object::Reference(pid)]);
        pages.set("Count", 1i64);
        doc.objects.insert(tree_id, Object::Dictionary(pages));
        let mut cat = Dictionary::new();
        cat.set("Type", "Catalog");
        cat.set("Pages", Object::Reference(tree_id));
        let root_id = doc.add_object(Object::Dictionary(cat));
        doc.trailer.set("Root", Object::Reference(root_id));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    // Build an 80x80 RGB image with a bright RED secret square in its top-left pixel quadrant (x in 8..28, y in 8..28)
    // and a bright GREEN safe square in its bottom-right pixel quadrant (x in 52..72, y in 52..72).
    let make_rgb_stream = || -> Stream {
        let mut data = vec![240u8; 80 * 80 * 3];
        for y in 8..28 {
            for x in 8..28 {
                let o = (y * 80 + x) * 3;
                data[o] = 240; data[o + 1] = 10; data[o + 2] = 10; // RED secret
            }
        }
        for y in 52..72 {
            for x in 52..72 {
                let o = (y * 80 + x) * 3;
                data[o] = 10; data[o + 1] = 220; data[o + 2] = 20; // GREEN safe
            }
        }
        let mut d = Dictionary::new();
        d.set("Type", "XObject");
        d.set("Subtype", "Image");
        d.set("Width", 80i64);
        d.set("Height", 80i64);
        d.set("ColorSpace", "DeviceRGB");
        d.set("BitsPerComponent", 8i64);
        Stream::new(d, data)
    };

    // Map image pixel box [px0..px1, py0..py1] (top-down in 80x80) through CTM & page /Rotate into UI NormRect.
    let pixel_box_to_ui_norm = |ctm: [f32; 6], rotate: i64, px0: f32, py0: f32, px1: f32, py1: f32| -> NormRect {
        let u0 = px0 / 80.0;
        let u1 = px1 / 80.0;
        let v0 = 1.0 - py1 / 80.0;
        let v1 = 1.0 - py0 / 80.0;
        let pts = [(u0, v0), (u1, v0), (u0, v1), (u1, v1)]
            .map(|(u, v)| (ctm[0] * u + ctm[2] * v + ctm[4], ctm[1] * u + ctm[3] * v + ctm[5]));
        let geom = crate::coords::PageGeometry {
            media_box: [0.0, 0.0, 360.0, 360.0],
            crop_box: [0.0, 0.0, 360.0, 360.0],
            rotation: (rotate / 90) as i32,
        };
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (x, y) in pts {
            let (nx, ny) = geom.pdf_point_to_norm_ui(x, y);
            min_x = min_x.min(nx);
            min_y = min_y.min(ny);
            max_x = max_x.max(nx);
            max_y = max_y.max(ny);
        }
        NormRect {
            x: (min_x - 0.01).max(0.0),
            y: (min_y - 0.01).max(0.0),
            w: (max_x - min_x + 0.02).min(1.0),
            h: (max_y - min_y + 0.02).min(1.0),
        }
    };

    // 1. Test rotated 90°, 180°, 270°, horizontally flipped, skewed 10°, and /Rotate 90 page!
    let rad10 = 10.0f32.to_radians();
    let (s10, c10) = (rad10.sin(), rad10.cos());
    let cases: &[(&str, [f32; 6], i64)] = &[
        ("rot90", [0.0, 200.0, -200.0, 0.0, 280.0, 80.0], 0),
        ("rot180", [-200.0, 0.0, 0.0, -200.0, 280.0, 280.0], 0),
        ("rot270", [0.0, -200.0, 200.0, 0.0, 80.0, 280.0], 0),
        ("flip_h", [-200.0, 0.0, 0.0, 200.0, 280.0, 80.0], 0),
        ("skew_10deg", [180.0 * c10, 180.0 * s10, -180.0 * s10, 180.0 * c10, 100.0, 70.0], 0),
        ("page_rotate_90_and_img_rot90", [0.0, 200.0, -200.0, 0.0, 280.0, 80.0], 90),
    ];
    for &(label, ctm, rot) in cases {
        let pdf = make_img_pdf(make_rgb_stream(), vec![], ctm, rot);
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes(&format!("{label}.pdf"), pdf).unwrap();
        // Redact ONLY the RED secret square in pixel coords (8..28, 8..28) mapped through CTM + /Rotate.
        let nr = pixel_box_to_ui_norm(ctm, rot, 8.0, 8.0, 28.0, 28.0);
        mgr.apply_redactions(&info.doc_id, 0, &[nr], [0, 0, 0, 255])
            .unwrap_or_else(|e| panic!("{label}: apply_redactions failed: {e}"));
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        let mut saw_image = false;
        // Inspect EVERY Image stream in the file (including unreferenced orphans)
        for obj in ldoc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
            let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
            let cs = crate::compress::resolve_colorspace(&ldoc, &s.dict).unwrap();
            let crate::compress::DecodedPixels::Rgb(rgb) =
                crate::compress::decode_image_stream(&ldoc, s, iw, ih, &cs).unwrap()
            else {
                continue;
            };
            saw_image = true;
            // ZERO red pixels should survive ANYWHERE in the entire image!
            let mut red_px = 0usize;
            let mut green_px = 0usize;
            for chunk in rgb.chunks_exact(3) {
                if chunk[0] > 180 && chunk[1] < 60 && chunk[2] < 60 {
                    red_px += 1;
                }
                if chunk[1] > 170 && chunk[0] < 60 && chunk[2] < 60 {
                    green_px += 1;
                }
            }
            assert_eq!(red_px, 0, "{label}: RED secret pixels survived under redaction ({red_px})!");
            assert!(green_px >= 200, "{label}: GREEN safe pixels were mistakenly erased ({green_px})!");
        }
        assert!(saw_image, "{label}: no image stream found in output");
    }

    // 2. Image with /SMask where secret pattern lives EXCLUSIVELY inside the /SMask alpha channel!
    {
        let mut rgb_d = Dictionary::new();
        rgb_d.set("Type", "XObject");
        rgb_d.set("Subtype", "Image");
        rgb_d.set("Width", 80i64);
        rgb_d.set("Height", 80i64);
        rgb_d.set("ColorSpace", "DeviceRGB");
        rgb_d.set("BitsPerComponent", 8i64);
        let rgb_data = vec![20u8; 80 * 80 * 3]; // uniform dark RGB

        let mut sm_d = Dictionary::new();
        sm_d.set("Type", "XObject");
        sm_d.set("Subtype", "Image");
        sm_d.set("Width", 80i64);
        sm_d.set("Height", 80i64);
        sm_d.set("ColorSpace", "DeviceGray");
        sm_d.set("BitsPerComponent", 8i64);
        let mut sm_data = vec![0u8; 80 * 80];
        // Secret opaque glyph inside top-left (8..28, 8..28) in SMask; safe opaque square in bottom-right (52..72, 52..72)
        for y in 8..28 {
            for x in 8..28 {
                sm_data[y * 80 + x] = if (x + y) % 2 == 0 { 255 } else { 0 };
            }
        }
        for y in 52..72 {
            for x in 52..72 {
                sm_data[y * 80 + x] = 255;
            }
        }
        let pdf = make_img_pdf(
            Stream::new(rgb_d, rgb_data),
            vec![("SMask", Stream::new(sm_d, sm_data))],
            [200.0, 0.0, 0.0, 200.0, 80.0, 80.0],
            0,
        );
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("smask.pdf", pdf).unwrap();
        let nr = pixel_box_to_ui_norm([200.0, 0.0, 0.0, 200.0, 80.0, 80.0], 0, 6.0, 6.0, 30.0, 30.0);
        mgr.apply_redactions(&info.doc_id, 0, &[nr], [0, 0, 0, 255])
            .expect("apply_redactions on SMask image");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        // Check EVERY Gray stream (any SMask, referenced or orphan): top-left checkerboard pattern MUST be gone!
        for obj in ldoc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            let cs = crate::compress::resolve_colorspace(&ldoc, &s.dict);
            if let Some(cs) = cs {
                let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
                let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
                if let Some(crate::compress::DecodedPixels::Gray(g)) =
                    crate::compress::decode_image_stream(&ldoc, s, iw, ih, &cs)
                {
                    // Inside the redacted top-left (fraction [10/80..26/80], strictly inside
                    // the [6/80..30/80] redaction box regardless of resampled rendered dimensions),
                    // all alpha values must be constant (no secret checkerboard)!
                    let x0 = ((10 * iw) / 80).max(1);
                    let x1 = ((26 * iw) / 80).min(iw);
                    let y0 = ((10 * ih) / 80).max(1);
                    let y1 = ((26 * ih) / 80).min(ih);
                    let first = g[(y0 * iw + x0) as usize];
                    let mut diffs = 0usize;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            if g[(y * iw + x) as usize] != first {
                                diffs += 1;
                            }
                        }
                    }
                    assert_eq!(diffs, 0, "SMask still preserves secret checkerboard pattern ({diffs} differing pixels)!");
                }
            }
        }
    }

    // 3. CMYK top-level image
    {
        let mut cmyk_d = Dictionary::new();
        cmyk_d.set("Type", "XObject");
        cmyk_d.set("Subtype", "Image");
        cmyk_d.set("Width", 80i64);
        cmyk_d.set("Height", 80i64);
        cmyk_d.set("ColorSpace", "DeviceCMYK");
        cmyk_d.set("BitsPerComponent", 8i64);
        let mut data = vec![0u8; 80 * 80 * 4]; // pure white paper in CMYK
        // Secret pure Magenta+Yellow (= red) in top-left (8..28, 8..28)
        for y in 8..28 {
            for x in 8..28 {
                let o = (y * 80 + x) * 4;
                data[o] = 0; data[o + 1] = 240; data[o + 2] = 240; data[o + 3] = 0;
            }
        }
        // Safe pure Cyan in bottom-right (52..72, 52..72)
        for y in 52..72 {
            for x in 52..72 {
                let o = (y * 80 + x) * 4;
                data[o] = 240; data[o + 1] = 0; data[o + 2] = 0; data[o + 3] = 0;
            }
        }
        let ctm = [200.0, 0.0, 0.0, 200.0, 80.0, 80.0];
        let pdf = make_img_pdf(Stream::new(cmyk_d, data), vec![], ctm, 0);
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("cmyk.pdf", pdf).unwrap();
        let nr = pixel_box_to_ui_norm(ctm, 0, 8.0, 8.0, 28.0, 28.0);
        mgr.apply_redactions(&info.doc_id, 0, &[nr], [0, 0, 0, 255])
            .expect("apply_redactions on CMYK image");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        let mut saw_cmyk_or_rgb = false;
        for obj in ldoc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
            let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
            let cs = crate::compress::resolve_colorspace(&ldoc, &s.dict).unwrap();
            if let Some(crate::compress::DecodedPixels::Rgb(rgb)) =
                crate::compress::decode_image_stream(&ldoc, s, iw, ih, &cs)
            {
                saw_cmyk_or_rgb = true;
                // Redacted top-left (10..26, 10..26) must now be black (no red/magenta surviving)
                let mut red_px = 0usize;
                for y in 10..26 {
                    for x in 10..26 {
                        let o = ((y * iw + x) * 3) as usize;
                        if rgb[o] > 80 || rgb[o + 1] > 80 || rgb[o + 2] > 80 {
                            red_px += 1;
                        }
                    }
                }
                assert_eq!(red_px, 0, "CMYK secret pixels survived ({red_px})!");
            }
        }
        assert!(saw_cmyk_or_rgb, "no decoded image stream found after CMYK redaction");
    }

    // 4. Top-level 1-bit /ImageMask true
    {
        let mut mask_d = Dictionary::new();
        mask_d.set("Type", "XObject");
        mask_d.set("Subtype", "Image");
        mask_d.set("Width", 80i64);
        mask_d.set("Height", 80i64);
        mask_d.set("BitsPerComponent", 1i64);
        mask_d.set("ImageMask", true);
        let row_bytes = 10usize;
        let mut bits = vec![0xFFu8; row_bytes * 80]; // 1 = transparent, 0 = painted ink
        // Secret ink in top-left (8..28, 8..28) and safe ink in bottom-right (52..72, 52..72)
        for y in 8..28 {
            for x in 8..28 {
                bits[y * row_bytes + x / 8] &= !(1u8 << (7 - (x % 8)));
            }
        }
        for y in 52..72 {
            for x in 52..72 {
                bits[y * row_bytes + x / 8] &= !(1u8 << (7 - (x % 8)));
            }
        }
        let ctm = [200.0, 0.0, 0.0, 200.0, 80.0, 80.0];
        let pdf = make_img_pdf(Stream::new(mask_d, bits), vec![], ctm, 0);
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("imagemask.pdf", pdf).unwrap();
        let nr = pixel_box_to_ui_norm(ctm, 0, 8.0, 8.0, 28.0, 28.0);
        mgr.apply_redactions(&info.doc_id, 0, &[nr], [255, 255, 255, 255])
            .expect("apply_redactions on top-level ImageMask");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let ldoc = Document::load_mem(&out).unwrap();
        // Verify temporary scrub identity nonce mark was stripped before saving.
        for obj in ldoc.objects.values() {
            if let Object::Stream(s) = obj {
                let raw = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                assert!(
                    !raw.windows(8).any(|w| w == b"RpScrub_"),
                    "temporary RpScrub_ mark tag leaked into saved PDF stream!"
                );
            }
        }
        for obj in ldoc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            let iw = s.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap() as u32;
            let ih = s.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap() as u32;
            if s.dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) {
                panic!("original unredacted ImageMask stream survived in output!");
            }
            if let Some(cs) = crate::compress::resolve_colorspace(&ldoc, &s.dict) {
                if let Some(crate::compress::DecodedPixels::Rgb(rgb)) =
                    crate::compress::decode_image_stream(&ldoc, s, iw, ih, &cs)
                {
                    // Redacted with WHITE fill -> top-left must be bright white (>= 240), bottom-right still dark ink
                    let mut dark_secret = 0usize;
                    let mut dark_safe = 0usize;
                    for y in 10..26 {
                        for x in 10..26 {
                            let o = ((y * iw + x) * 3) as usize;
                            if rgb[o] < 200 { dark_secret += 1; }
                        }
                    }
                    for y in 54..70 {
                        for x in 54..70 {
                            let o = ((y * iw + x) * 3) as usize;
                            if rgb[o] < 80 { dark_safe += 1; }
                        }
                    }
                    assert_eq!(dark_secret, 0, "ImageMask secret ink survived ({dark_secret})!");
                    assert!(dark_safe > 100, "ImageMask safe ink was lost ({dark_safe})!");
                }
            }
        }
    }

    // 5. A.8: Negative dimensions & u32 overflow in decode_mask_stream / Width / Height must return Err, never panic.
    {
        let single = build_two_corner_scan_clean_pdf();
        for &(bad_w, bad_h) in &[(-1i64, 100i64), (100i64, -5i64), (65536i64, 65536i64)] {
            let mut doc = Document::load_mem(&single).unwrap();
            let (fg_id, bg_id_opt) = page_scan_clean_form_streams(&doc, 1)[0];
            let bg_raw = bg_id_opt.and_then(|bid| match doc.get_object(bid) {
                Ok(Object::Stream(bs)) => Some(bs.content.clone()),
                _ => None,
            });
            if let Ok(Object::Stream(ref mut fs)) = doc.get_object_mut(fg_id) {
                fs.dict.set("Width", bad_w);
                fs.dict.set("Height", bad_h);
                fs.dict.remove(b"Filter");
                fs.content = vec![0u8; 16];
            }
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();
            let mut child_raws = vec![vec![0u8; 16]];
            if let Some(b) = bg_raw {
                child_raws.push(b);
            }
            let hit = crate::redact::ScanCleanFormHit {
                matrix: [360.0, 0.0, 0.0, 360.0, 0.0, 0.0],
                child_raw_streams: child_raws,
            };
            let res = crate::redact::scrub_scan_clean_forms_by_raw_match(
                &bytes,
                0,
                &[[0.0, 0.0, 360.0, 360.0]],
                [0, 0, 0, 255],
                &[hit],
            );
            assert!(res.is_err(), "expected Err for invalid dimensions ({bad_w}, {bad_h}), got Ok");
        }
    }
}

fn build_multi_page_plain_pdf(num_pages: usize) -> Vec<u8> {
    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).unwrap();
    let base_bytes = mgr.get_raw_bytes(&info.doc_id).unwrap();
    let mut tmp_paths = Vec::new();
    let mut inputs = Vec::new();
    for i in 0..num_pages {
        let m = DocumentManager::new();
        let di = m.open_bytes(&format!("p{i}.pdf"), base_bytes.clone()).unwrap();
        m.add_text_object(
            &di.doc_id,
            0,
            &format!("Page {} Content", i + 1),
            0.12,
            0.15,
            "Arial",
            false,
            false,
            14.0,
            [0, 0, 0, 255],
        )
        .unwrap();
        let p = std::env::temp_dir().join(format!("rustpdf_b_mp_{}_{i}.pdf", std::process::id()));
        std::fs::write(&p, m.get_raw_bytes(&di.doc_id).unwrap()).unwrap();
        inputs.push(crate::MergeInput::Pdf {
            path: p.to_string_lossy().to_string(),
            password: None,
        });
        tmp_paths.push(p);
    }
    let merged_path = std::env::temp_dir().join(format!("rustpdf_b_mp_merged_{}.pdf", std::process::id()));
    mgr.merge_files_to_pdf(&inputs, None, merged_path.to_str().unwrap())
        .unwrap();
    let bytes = std::fs::read(&merged_path).unwrap();
    let _ = std::fs::remove_file(&merged_path);
    for p in tmp_paths {
        let _ = std::fs::remove_file(p);
    }
    bytes
}

#[test]
fn test_b1_derived_ops_preserve_protection() {
    let plain_4p = build_multi_page_plain_pdf(4);
    let pid = std::process::id();

    for kind in ProtKind::ALL {
        let enc = encrypt_for_test(&plain_4p, kind);
        let src_path = std::env::temp_dir().join(format!("rustpdf_b1_{pid}_{kind:?}.pdf"));
        std::fs::write(&src_path, &enc).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(src_path.to_str().unwrap(), kind.user_pw().map(str::to_string))
            .unwrap();
        assert_eq!(info.page_count, 4);

        // 1. split_pdf_to_folder
        let split_dir = std::env::temp_dir().join(format!("rustpdf_b1_split_{pid}_{kind:?}"));
        let _ = std::fs::remove_dir_all(&split_dir);
        let split_files = mgr
            .split_pdf_to_folder(&info.doc_id, &[vec![0, 1], vec![2, 3]], split_dir.to_str().unwrap(), "chunk")
            .unwrap();
        assert_eq!(split_files.len(), 2);
        for sf in &split_files {
            let b = std::fs::read(sf).unwrap();
            assert_protection_preserved(&b, kind, "split_pdf_to_folder");
            let di = mgr.open_pdf(sf, kind.user_pw().map(str::to_string)).unwrap();
            assert_eq!(di.page_count, 2);
        }
        let _ = std::fs::remove_dir_all(&split_dir);

        // 2. extract_pages_to_file
        let ext_path = std::env::temp_dir().join(format!("rustpdf_b1_ext_{pid}_{kind:?}.pdf"));
        mgr.extract_pages_to_file(&info.doc_id, &[0, 2], ext_path.to_str().unwrap())
            .unwrap();
        let ext_bytes = std::fs::read(&ext_path).unwrap();
        assert_protection_preserved(&ext_bytes, kind, "extract_pages_to_file");
        let _ = std::fs::remove_file(&ext_path);

        // 3. extract_pages_to_doc (detached tab must carry protection + password and remain editable)
        let ext_doc = mgr.extract_pages_to_doc(&info.doc_id, &[1, 3]).unwrap();
        assert_eq!(ext_doc.page_count, 2);
        let ext_doc_bytes = mgr.get_raw_bytes(&ext_doc.doc_id).unwrap();
        assert_protection_preserved(&ext_doc_bytes, kind, "extract_pages_to_doc");
        assert!(mgr.get_doc_metadata(&ext_doc.doc_id).unwrap().is_encrypted);
        mgr.add_page_annotation(
            &ext_doc.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.3,
                y: 0.3,
                contents: "On extracted tab".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap();
        assert_protection_preserved(
            &mgr.get_raw_bytes(&ext_doc.doc_id).unwrap(),
            kind,
            "extract_pages_to_doc_after_edit",
        );

        // 4. build_nup_to_file
        let nup_path = std::env::temp_dir().join(format!("rustpdf_b1_nup_{pid}_{kind:?}.pdf"));
        mgr.build_nup_to_file(
            &info.doc_id, 2, 1, 595.28, 841.89, 18.0, 10.0, true, nup_path.to_str().unwrap(),
        )
        .unwrap();
        assert_protection_preserved(&std::fs::read(&nup_path).unwrap(), kind, "build_nup_to_file");
        let _ = std::fs::remove_file(&nup_path);

        // 5. build_nup_to_doc
        let nup_doc = mgr
            .build_nup_to_doc(&info.doc_id, 2, 1, 595.28, 841.89, 18.0, 10.0, false)
            .unwrap();
        assert_eq!(nup_doc.page_count, 2);
        assert_protection_preserved(&mgr.get_raw_bytes(&nup_doc.doc_id).unwrap(), kind, "build_nup_to_doc");
        mgr.rotate_pages(&nup_doc.doc_id, &[0], 1).unwrap();
        assert_protection_preserved(
            &mgr.get_raw_bytes(&nup_doc.doc_id).unwrap(),
            kind,
            "build_nup_to_doc_after_edit",
        );

        // 6. build_booklet_to_file
        let bk_path = std::env::temp_dir().join(format!("rustpdf_b1_bk_{pid}_{kind:?}.pdf"));
        mgr.build_booklet_to_file(
            &info.doc_id, 841.89, 595.28, 12.0, true, false, bk_path.to_str().unwrap(),
        )
        .unwrap();
        assert_protection_preserved(&std::fs::read(&bk_path).unwrap(), kind, "build_booklet_to_file");
        let _ = std::fs::remove_file(&bk_path);

        // 7. build_booklet_to_doc
        let bk_doc = mgr
            .build_booklet_to_doc(&info.doc_id, 841.89, 595.28, 12.0, false, false)
            .unwrap();
        assert_protection_preserved(&mgr.get_raw_bytes(&bk_doc.doc_id).unwrap(), kind, "build_booklet_to_doc");
        mgr.rotate_pages(&bk_doc.doc_id, &[0], 1).unwrap();
        assert_protection_preserved(
            &mgr.get_raw_bytes(&bk_doc.doc_id).unwrap(),
            kind,
            "build_booklet_to_doc_after_edit",
        );

        let _ = std::fs::remove_file(&src_path);
    }
}

#[test]
fn test_b2_undo_redo_tracks_password_and_is_atomic_on_error() {
    let plain = build_plain_text_and_image_pdf();

    // Path 1: set password -> undo -> redo -> edit, AND set password -> undo -> edit -> undo -> redo
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("plain.pdf", plain.clone()).unwrap();
        assert!(!mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);

        mgr.set_doc_password(&info.doc_id, Some("SetPw123".into())).unwrap();
        assert!(mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);
        assert_eq!(mgr.get_doc_password(&info.doc_id).as_deref(), Some("SetPw123"));

        // Undo setting password -> back to unencrypted with password=None
        mgr.undo(&info.doc_id).unwrap();
        assert!(!mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);
        assert_eq!(mgr.get_doc_password(&info.doc_id), None);

        // Redo setting password -> back to encrypted with password="SetPw123"
        mgr.redo(&info.doc_id).unwrap();
        assert!(mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);
        assert_eq!(mgr.get_doc_password(&info.doc_id).as_deref(), Some("SetPw123"));
        // Editing after redo must succeed and keep "SetPw123"
        mgr.rotate_pages(&info.doc_id, &[0], 1).unwrap();
        let b_enc = mgr.get_raw_bytes(&info.doc_id).unwrap();
        crate::pdfium_ffi::with_pdfium(|api| {
            assert!(crate::pdfium_ffi::OwnedDoc::from_bytes(api, b_enc.clone(), None).is_err());
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, b_enc.clone(), Some("SetPw123"))?;
            assert_eq!(d.page_count(), 1);
            Ok(())
        })
        .unwrap();

        // Now undo rotate + undo set_password -> edit on plain -> undo -> redo
        mgr.undo(&info.doc_id).unwrap();
        mgr.undo(&info.doc_id).unwrap();
        assert_eq!(mgr.get_doc_password(&info.doc_id), None);
        assert!(!mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);
        mgr.rotate_pages(&info.doc_id, &[0], 1)
            .expect("edit after undoing set_doc_password must succeed");
        assert_eq!(mgr.get_doc_info(&info.doc_id).unwrap().pages[0].rotation, 1);
        mgr.undo(&info.doc_id).unwrap();
        assert_eq!(mgr.get_doc_info(&info.doc_id).unwrap().pages[0].rotation, 0);
        mgr.redo(&info.doc_id).unwrap();
        assert_eq!(mgr.get_doc_info(&info.doc_id).unwrap().pages[0].rotation, 1);
    }

    // Path 2: remove password -> undo -> edit
    {
        let enc = encrypt_for_test(&plain, ProtKind::Aes128User);
        let p = std::env::temp_dir().join(format!("rustpdf_b2_rm_{}.pdf", std::process::id()));
        std::fs::write(&p, &enc).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(p.to_str().unwrap(), ProtKind::Aes128User.user_pw().map(str::to_string))
            .unwrap();

        mgr.set_doc_password(&info.doc_id, None).unwrap();
        assert!(!mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);
        assert_eq!(mgr.get_doc_password(&info.doc_id), None);

        mgr.undo(&info.doc_id)
            .expect("undo after removing password must restore password and succeed");
        assert!(mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);
        assert_eq!(
            mgr.get_doc_password(&info.doc_id).as_deref(),
            ProtKind::Aes128User.user_pw()
        );
        mgr.rotate_pages(&info.doc_id, &[0], 1)
            .expect("edit after undoing remove_password must succeed");
        assert_protection_preserved(
            &mgr.get_raw_bytes(&info.doc_id).unwrap(),
            ProtKind::Aes128User,
            "undo_remove_pw_then_edit",
        );
        let _ = std::fs::remove_file(&p);
    }

    // Path 3: change password -> undo -> edit
    {
        let enc = encrypt_for_test(&plain, ProtKind::Aes128User);
        let p = std::env::temp_dir().join(format!("rustpdf_b2_chg_{}.pdf", std::process::id()));
        std::fs::write(&p, &enc).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(p.to_str().unwrap(), ProtKind::Aes128User.user_pw().map(str::to_string))
            .unwrap();

        mgr.set_doc_password(&info.doc_id, Some("NewPw999".into())).unwrap();
        assert_eq!(mgr.get_doc_password(&info.doc_id).as_deref(), Some("NewPw999"));

        mgr.undo(&info.doc_id)
            .expect("undo after changing password must restore old password");
        assert_eq!(
            mgr.get_doc_password(&info.doc_id).as_deref(),
            ProtKind::Aes128User.user_pw()
        );
        mgr.rotate_pages(&info.doc_id, &[0], 1)
            .expect("edit after undoing password change must succeed");
        assert_protection_preserved(
            &mgr.get_raw_bytes(&info.doc_id).unwrap(),
            ProtKind::Aes128User,
            "undo_change_pw_then_edit",
        );
        let _ = std::fs::remove_file(&p);
    }

    // Path 4: failed undo leaves session completely intact (no partial mutation / corruption)
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("atomic.pdf", plain.clone()).unwrap();
        mgr.rotate_pages(&info.doc_id, &[0], 1).unwrap();
        let bytes_before = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let rev_before = mgr.get_doc_info(&info.doc_id).unwrap().revision;
        // Inject a corrupt entry on top of undo_stack to force compute_pages failure.
        mgr.push_corrupt_undo_for_test(&info.doc_id, b"corrupt non-pdf bytes".to_vec(), None);
        let err = mgr.undo(&info.doc_id);
        assert!(err.is_err(), "corrupt undo entry must return Err");
        assert_eq!(
            mgr.get_raw_bytes(&info.doc_id).unwrap(),
            bytes_before,
            "failed undo must not mutate session bytes"
        );
        let after = mgr.get_doc_info(&info.doc_id).unwrap();
        assert_eq!(after.revision, rev_before, "failed undo must not bump revision");
        assert!(!after.can_redo, "failed undo must not push onto redo_stack");
        assert!(after.can_undo, "failed undo must keep undo_stack intact");
        assert_eq!(after.pages[0].rotation, 1);
        // Session must still be usable for edits
        mgr.rotate_pages(&info.doc_id, &[0], 1)
            .expect("session must remain editable after a failed undo");
    }
}

#[test]
fn test_b3_unencrypted_pdf_opened_with_extra_password_edits_freely() {
    let plain = build_plain_text_and_image_pdf();
    let p = std::env::temp_dir().join(format!("rustpdf_b3_{}.pdf", std::process::id()));
    std::fs::write(&p, &plain).unwrap();

    // Direct decrypt_for_edit with superfluous password on unencrypted PDF must succeed with None protection
    let (plain_out, prot_out) =
        crate::security::decrypt_for_edit(&plain, Some("UnneededPassword"))
            .expect("decrypt_for_edit must treat unencrypted PDF with extra password as normal");
    assert!(prot_out.is_none(), "unencrypted PDF must produce None protection");
    assert_eq!(plain_out, plain);

    let mgr = DocumentManager::new();
    let info = mgr
        .open_pdf(p.to_str().unwrap(), Some("UnneededPassword".into()))
        .expect("open unencrypted PDF with extra password");
    assert_eq!(mgr.get_doc_password(&info.doc_id), None);
    let meta = mgr.get_doc_metadata(&info.doc_id).unwrap();
    assert!(!meta.is_encrypted, "unencrypted PDF must report is_encrypted=false");

    // All edit operations must work freely without error
    mgr.rotate_pages(&info.doc_id, &[0], 1).unwrap();
    mgr.set_doc_metadata(
        &info.doc_id,
        &crate::PdfMetadataUpdate {
            title: "Normal Title".into(),
            author: "Author".into(),
            subject: "".into(),
            keywords: "".into(),
        },
    )
    .unwrap();
    mgr.add_page_annotation(
        &info.doc_id,
        0,
        &crate::CreateAnnotationReq::Note {
            x: 0.2,
            y: 0.2,
            contents: "Note".into(),
            color_rgba: [255, 220, 0, 255],
        },
    )
    .unwrap();
    mgr.compress_pdf(&info.doc_id, crate::CompressPreset::Balanced).unwrap();
    mgr.apply_redactions(
        &info.doc_id,
        0,
        &[NormRect { x: 0.08, y: 0.12, w: 0.40, h: 0.08 }],
        [0, 0, 0, 255],
    )
    .unwrap();
    assert!(!crate::security::is_pdf_encrypted(
        &mgr.get_raw_bytes(&info.doc_id).unwrap()
    ));

    let _ = std::fs::remove_file(&p);
}

/// Rewrite a standard encrypted PDF (with classic xref/trailer) so its trailer `/ID` points to
/// an indirect object (`<id_obj> 0 R`).
fn make_indirect_file_id_pdf(enc_bytes: &[u8]) -> Vec<u8> {
    let xref_pos = enc_bytes
        .windows(6)
        .rposition(|w| w == b"\nxref\n" || w == b"\nxref\r" || w == b"\rxref\n" || w == b"\rxref\r")
        .map(|p| p + 1)
        .expect("classic xref table");
    let trailer_rel = enc_bytes[xref_pos..]
        .windows(7)
        .position(|w| w == b"trailer")
        .expect("trailer keyword");
    let trailer_pos = xref_pos + trailer_rel;
    let startxref_rel = enc_bytes[trailer_pos..]
        .windows(9)
        .position(|w| w == b"startxref")
        .expect("startxref keyword");
    let startxref_pos = trailer_pos + startxref_rel;

    let trailer_slice = &enc_bytes[trailer_pos..startxref_pos];
    let id_key_pos = trailer_slice
        .windows(3)
        .position(|w| w == b"/ID")
        .expect("/ID in trailer");
    let arr_start = trailer_slice[id_key_pos..]
        .iter()
        .position(|&b| b == b'[')
        .map(|p| id_key_pos + p)
        .expect("[ in /ID");
    let arr_end = trailer_slice[arr_start..]
        .iter()
        .position(|&b| b == b']')
        .map(|p| arr_start + p + 1)
        .expect("] in /ID");
    let id_array_raw = trailer_slice[arr_start..arr_end].to_vec();

    // Parse /Size from trailer
    let size_pos = trailer_slice
        .windows(5)
        .position(|w| w == b"/Size")
        .expect("/Size in trailer");
    let mut p = size_pos + 5;
    while p < trailer_slice.len() && trailer_slice[p].is_ascii_whitespace() {
        p += 1;
    }
    let num_start = p;
    while p < trailer_slice.len() && trailer_slice[p].is_ascii_digit() {
        p += 1;
    }
    let old_size: u32 = std::str::from_utf8(&trailer_slice[num_start..p])
        .unwrap()
        .parse()
        .unwrap();
    let new_obj_num = old_size;
    let new_size = old_size + 1;

    // Build output: objects before xref + new indirect /ID object + updated xref + updated trailer + startxref
    let mut out = Vec::with_capacity(enc_bytes.len() + 256);
    out.extend_from_slice(&enc_bytes[..xref_pos]);
    let new_obj_offset = out.len();
    out.extend_from_slice(format!("{new_obj_num} 0 obj\n").as_bytes());
    out.extend_from_slice(&id_array_raw);
    out.extend_from_slice(b"\nendobj\n");

    let new_xref_pos = out.len();
    out.extend_from_slice(&enc_bytes[xref_pos..trailer_pos]);
    // Add subsection for the new indirect /ID object
    out.extend_from_slice(
        format!("{new_obj_num} 1\n{new_obj_offset:010} 00000 n \n").as_bytes(),
    );

    // Rewrite trailer replacing /ID [...] with /ID <new_obj_num> 0 R and /Size
    let mut new_trailer = Vec::new();
    new_trailer.extend_from_slice(&trailer_slice[..arr_start]);
    new_trailer.extend_from_slice(format!(" {new_obj_num} 0 R").as_bytes());
    new_trailer.extend_from_slice(&trailer_slice[arr_end..]);
    let new_trailer_str = String::from_utf8_lossy(&new_trailer).into_owned();
    let old_size_tok = format!("/Size {old_size}");
    let new_size_tok = format!("/Size {new_size}");
    let patched_trailer = new_trailer_str.replace(&old_size_tok, &new_size_tok);
    out.extend_from_slice(patched_trailer.as_bytes());
    out.extend_from_slice(format!("startxref\n{new_xref_pos}\n%%EOF").as_bytes());
    out
}

#[test]
fn test_b4_indirect_file_id_in_trailer_preserved_on_edit_and_sign() {
    let plain = build_plain_text_and_image_pdf();
    let pid = std::process::id();

    for kind in [ProtKind::Aes128User, ProtKind::Aes256User] {
        let enc = encrypt_for_test(&plain, kind);
        let indirect_id_pdf = make_indirect_file_id_pdf(&enc);

        // Sanity: verify trailer /ID is actually an indirect reference and PDFium opens it.
        let probe = lopdf::Document::load_mem(&indirect_id_pdf).unwrap();
        assert!(
            matches!(probe.trailer.get(b"ID"), Ok(lopdf::Object::Reference(_))),
            "fixture must have indirect /ID reference for {kind:?}"
        );
        crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(
                api,
                indirect_id_pdf.clone(),
                kind.user_pw(),
            )?;
            assert_eq!(d.page_count(), 1);
            Ok(())
        })
        .expect("PDFium must open indirect-/ID PDF");

        // 1. Edit + save must resolve /ID and keep file openable with original password & permissions.
        let path = std::env::temp_dir().join(format!("rustpdf_b4_{pid}_{kind:?}.pdf"));
        std::fs::write(&path, &indirect_id_pdf).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(path.to_str().unwrap(), kind.user_pw().map(str::to_string))
            .unwrap();
        mgr.add_page_annotation(
            &info.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.25,
                y: 0.25,
                contents: "Indirect ID note".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap_or_else(|e| panic!("edit on indirect-/ID {kind:?} failed: {e}"));
        let edited = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert_protection_preserved(&edited, kind, "indirect_id_edit");
        // Verify saved trailer /ID is direct (not a dangling reference)
        let check = lopdf::Document::load_mem_with_options(
            &edited,
            lopdf::LoadOptions::with_password(kind.user_pw().unwrap()),
        )
        .unwrap();
        assert!(
            matches!(check.trailer.get(b"ID"), Ok(lopdf::Object::Array(_))),
            "saved trailer /ID must be a direct array, not a dangling ref ({kind:?})"
        );

        // 2. Sign on indirect-/ID PDF must preserve encryption + valid signature
        let info2 = mgr
            .open_pdf(path.to_str().unwrap(), kind.user_pw().map(str::to_string))
            .unwrap();
        mgr.sign_pdf(
            &info2.doc_id,
            &crate::SignPdfReq {
                source: crate::types::SignCertSource::SelfSigned {
                    common_name: "Indirect ID Signer".into(),
                },
                page_index: 0,
                rect: NormRect { x: 0.6, y: 0.75, w: 0.3, h: 0.12 },
                signer_label: "Indirect ID Signer".into(),
                reason: "Test".into(),
                location: "VN".into(),
                stamp_png_bytes: None,
            },
        )
        .unwrap_or_else(|e| panic!("sign on indirect-/ID {kind:?} failed: {e}"));
        let sigs = mgr.verify_pdf_signatures(&info2.doc_id).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
        assert_protection_preserved(
            &mgr.get_raw_bytes(&info2.doc_id).unwrap(),
            kind,
            "indirect_id_sign",
        );

        let _ = std::fs::remove_file(&path);
    }
}

/// Build an encrypted PDF 1.5+ file with real encrypted `/ObjStm` AND `/XRef` stream.
fn build_encrypted_objstm_xref_pdf(
    plain: &[u8],
    use_v5: bool,
    user_pw: &str,
    owner_pw: &str,
    perms: lopdf::Permissions,
) -> Vec<u8> {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
    use lopdf::{Dictionary, Document, EncryptionState, EncryptionVersion, Object, ObjectStream, Stream, StringFormat};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    let mut doc = Document::load_mem(plain).unwrap();
    doc.version = if use_v5 { "2.0".into() } else { "1.5".into() };
    let id_bytes = vec![0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6, 0x07, 0x18, 0x29, 0x3A, 0x4B, 0x5C, 0x6D, 0x7E, 0x8F, 0x90];
    doc.trailer.set(
        b"ID",
        Object::Array(vec![
            Object::String(id_bytes.clone(), StringFormat::Hexadecimal),
            Object::String(id_bytes, StringFormat::Hexadecimal),
        ]),
    );

    let state = if use_v5 {
        let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        let fk = [0x55u8; 32];
        EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
            file_encryption_key: &fk,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner_pw,
            user_password: user_pw,
            permissions: perms,
        })
        .unwrap()
    } else {
        let cf: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
        EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner_pw,
            user_password: user_pw,
            permissions: perms,
        })
        .unwrap()
    };

    // Pack compressible non-stream dictionary objects into an ObjectStream
    let mut obj_stream = ObjectStream::builder().build();
    let mut compressed_ids = BTreeSet::new();
    let candidate_ids: Vec<(u32, u16)> = doc
        .objects
        .iter()
        .filter(|(&id, obj)| id.1 == 0 && ObjectStream::can_be_compressed(id, obj, &doc))
        .map(|(&id, _)| id)
        .collect();
    assert!(!candidate_ids.is_empty(), "need compressible objects for ObjStm");
    for id in candidate_ids {
        let obj = doc.objects.remove(&id).unwrap();
        obj_stream.add_object(id, obj).unwrap();
        compressed_ids.insert(id);
    }
    let sorted_compressed: Vec<(u32, u16)> = obj_stream.objects.keys().copied().collect();
    let objstm_stream = obj_stream.to_stream_object().unwrap();
    let objstm_id = doc.add_object(Object::Stream(objstm_stream));

    // Encrypt all remaining top-level objects (including the ObjStm stream itself!)
    for (&id, obj) in doc.objects.iter_mut() {
        lopdf::encryption::encrypt_object(&state, id, obj).unwrap();
    }
    let enc_dict = state.encode().unwrap();
    let encrypt_id = doc.add_object(Object::Dictionary(enc_dict));
    doc.trailer.set(b"Encrypt", Object::Reference(encrypt_id));

    // Serialize objects + binary Cross-Reference Stream (/Type /XRef)
    let mut out = Vec::new();
    out.extend_from_slice(format!("%PDF-{}\n%\u{00E2}\u{00E3}\u{00CF}\u{00D3}\n", doc.version).as_bytes());
    let mut xref_entries: BTreeMap<u32, (u8, u32, u16)> = BTreeMap::new();
    xref_entries.insert(0, (0, 0, 65535));

    // Helper: serialize a single indirect object using a scratch lopdf Document? Better: format via lopdf::Object?
    // Actually we can serialize each object's exact PDF syntax cleanly via a tiny writer helper:
    let write_obj = |id: (u32, u16), obj: &Object, buf: &mut Vec<u8>| -> u32 {
        let off = buf.len() as u32;
        // Use a minimal 1-object lopdf save? No, we can write directly or use lopdf::Writer?
        // Actually lopdf's Object doesn't expose write_object directly, so write a small serializer:
        fn emit(o: &Object, w: &mut Vec<u8>) {
            match o {
                Object::Null => w.extend_from_slice(b"null"),
                Object::Boolean(b) => w.extend_from_slice(if *b { b"true" } else { b"false" }),
                Object::Integer(i) => w.extend_from_slice(i.to_string().as_bytes()),
                Object::Real(r) => w.extend_from_slice(format!("{r}").as_bytes()),
                Object::Name(n) => {
                    w.push(b'/');
                    for &b in n {
                        if b <= 0x20 || b >= 0x7F || b"()<>[]{}/%#".contains(&b) {
                            w.extend_from_slice(format!("#{b:02X}").as_bytes());
                        } else {
                            w.push(b);
                        }
                    }
                }
                Object::String(bytes, fmt) => match fmt {
                    StringFormat::Hexadecimal => {
                        w.push(b'<');
                        for &b in bytes {
                            w.extend_from_slice(format!("{b:02X}").as_bytes());
                        }
                        w.push(b'>');
                    }
                    StringFormat::Literal => {
                        w.push(b'(');
                        for &b in bytes {
                            match b {
                                b'\\' | b'(' | b')' => { w.push(b'\\'); w.push(b); }
                                b'\r' => w.extend_from_slice(b"\\r"),
                                _ => w.push(b),
                            }
                        }
                        w.push(b')');
                    }
                },
                Object::Array(arr) => {
                    w.push(b'[');
                    for (i, item) in arr.iter().enumerate() {
                        if i > 0 { w.push(b' '); }
                        emit(item, w);
                    }
                    w.push(b']');
                }
                Object::Dictionary(d) => {
                    w.extend_from_slice(b"<<");
                    for (k, v) in d.iter() {
                        w.push(b' ');
                        emit(&Object::Name(k.clone()), w);
                        w.push(b' ');
                        emit(v, w);
                    }
                    w.extend_from_slice(b" >>");
                }
                Object::Stream(s) => {
                    let mut d = s.dict.clone();
                    d.set(b"Length", Object::Integer(s.content.len() as i64));
                    emit(&Object::Dictionary(d), w);
                    w.extend_from_slice(b"\nstream\n");
                    w.extend_from_slice(&s.content);
                    w.extend_from_slice(b"\nendstream");
                }
                Object::Reference(r) => w.extend_from_slice(format!("{} {} R", r.0, r.1).as_bytes()),
            }
        }
        buf.extend_from_slice(format!("{} {} obj\n", id.0, id.1).as_bytes());
        emit(obj, buf);
        buf.extend_from_slice(b"\nendobj\n");
        off
    };

    for (&id, obj) in &doc.objects {
        let off = write_obj(id, obj, &mut out);
        xref_entries.insert(id.0, (1, off, id.1));
    }
    for (idx, cid) in sorted_compressed.iter().enumerate() {
        xref_entries.insert(cid.0, (2, objstm_id.0, idx as u16));
    }

    let xref_id = doc.max_id + 1;
    let xref_start = out.len();
    xref_entries.insert(xref_id, (1, xref_start as u32, 0));

    let size = xref_id + 1;
    let mut xref_data = Vec::with_capacity(size as usize * 7);
    for num in 0..size {
        let (t, f2, f3) = xref_entries.get(&num).copied().unwrap_or((0, 0, 65535));
        xref_data.push(t);
        xref_data.extend_from_slice(&f2.to_be_bytes());
        xref_data.extend_from_slice(&f3.to_be_bytes());
    }
    let mut xref_dict: Dictionary = doc.trailer.clone();
    xref_dict.set(b"Type", Object::Name(b"XRef".to_vec()));
    xref_dict.set(b"Size", Object::Integer(size as i64));
    xref_dict.set(
        b"W",
        Object::Array(vec![Object::Integer(1), Object::Integer(4), Object::Integer(2)]),
    );
    xref_dict.set(b"Length", Object::Integer(xref_data.len() as i64));
    let xref_stream = Stream::new(xref_dict, xref_data);
    write_obj((xref_id, 0), &Object::Stream(xref_stream), &mut out);
    out.extend_from_slice(format!("startxref\n{xref_start}\n%%EOF").as_bytes());
    out
}

#[test]
fn test_b5_extended_encryption_matrix() {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
    use lopdf::{Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream, StringFormat};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    let plain = build_plain_text_and_image_pdf();
    let pid = std::process::id();

    let add_xmp_metadata = |bytes: &[u8]| -> Vec<u8> {
        let mut doc = Document::load_mem(bytes).unwrap();
        let xmp = b"<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><dc:title>UnencryptedMeta</dc:title></rdf:RDF></x:xmpmeta><?xpacket end='w'?>".to_vec();
        let mut md = Dictionary::new();
        md.set(b"Type", Object::Name(b"Metadata".to_vec()));
        md.set(b"Subtype", Object::Name(b"XML".to_vec()));
        let md_id = doc.add_object(Object::Stream(Stream::new(md, xmp)));
        let root_id = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.get_dictionary_mut(root_id).unwrap().set(b"Metadata", Object::Reference(md_id));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    let make_enc = |base: &[u8], tag: &str, user_pw: &str, owner_pw: &str, perms: Permissions, build_state: fn(&mut Document, &str, &str, Permissions) -> EncryptionState| -> Vec<u8> {
        let mut doc = Document::load_mem(base).unwrap();
        if doc.trailer.get(b"ID").is_err() {
            let id_b = vec![0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40];
            doc.trailer.set(
                b"ID",
                Object::Array(vec![
                    Object::String(id_b.clone(), StringFormat::Hexadecimal),
                    Object::String(id_b, StringFormat::Hexadecimal),
                ]),
            );
        }
        let state = build_state(&mut doc, user_pw, owner_pw, perms);
        doc.encrypt(&state).unwrap_or_else(|e| panic!("encrypt {tag}: {e}"));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    let verify_roundtrip = |tag: &str, enc_bytes: Vec<u8>, user_pw: &str, owner_pw: &str, expected_perms: Permissions, expect_enc_meta: Option<bool>| {
        let p = std::env::temp_dir().join(format!("rustpdf_b5_{pid}_{tag}.pdf"));
        let saved_p = std::env::temp_dir().join(format!("rustpdf_b5_{pid}_{tag}_saved.pdf"));
        std::fs::write(&p, &enc_bytes).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(p.to_str().unwrap(), Some(user_pw.to_string()))
            .unwrap_or_else(|e| panic!("{tag}: open_pdf failed: {e}"));
        let before_annots = mgr.list_page_annotations(&info.doc_id, 0).unwrap().len();
        mgr.add_page_annotation(
            &info.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.4,
                y: 0.4,
                contents: format!("Note for {tag}"),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap_or_else(|e| panic!("{tag}: add_page_annotation failed: {e}"));
        mgr.save_doc(&info.doc_id, Some(saved_p.to_str().unwrap()))
            .unwrap_or_else(|e| panic!("{tag}: save_doc failed: {e}"));

        let saved = std::fs::read(&saved_p).unwrap();

        // Reopen with PDFium: correct pw opens, wrong pw & empty pw fail
        crate::pdfium_ffi::with_pdfium(|api| {
            assert!(
                crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved.clone(), None).is_err(),
                "{tag}: PDFium opened without password!"
            );
            assert!(
                crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved.clone(), Some("WrongPw_XYZ")).is_err(),
                "{tag}: PDFium opened with wrong password!"
            );
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved.clone(), Some(user_pw))?;
            assert_eq!(d.page_count(), 1);
            let annots = crate::annotations::list_page_annotations(api, &d, 0)?;
            assert_eq!(annots.len(), before_annots + 1, "{tag}: added annotation missing");
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{tag}: PDFium reopen failed: {e}"));

        // Verify permissions, owner password, and EncryptMetadata flag preserved
        let dec = Document::load_mem_with_options(&saved, lopdf::LoadOptions::with_password(user_pw))
            .unwrap_or_else(|e| panic!("{tag}: lopdf reopen with user pw failed: {e}"));
        let state = dec
            .encryption_state
            .as_ref()
            .unwrap_or_else(|| panic!("{tag}: encryption state missing after save!"));
        let enc_dict = state.encode().unwrap();
        let actual_p = enc_dict.get(b"P").unwrap().as_i64().unwrap() as u64;
        assert_eq!(
            actual_p & Permissions::all().bits(),
            expected_perms.bits(),
            "{tag}: permissions changed!"
        );
        if let Some(em) = expect_enc_meta {
            assert_eq!(
                state.encrypt_metadata(),
                em,
                "{tag}: EncryptMetadata changed from {em}!"
            );
        }
        // Owner password distinct from user password must still authenticate
        assert!(
            Document::load_mem_with_options(&saved, lopdf::LoadOptions::with_password(owner_pw)).is_ok(),
            "{tag}: owner password no longer opens file!"
        );

        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&saved_p);
    };

    // 1. RC4 40-bit (V1), distinct user/owner
    let rc4_40 = make_enc(
        &plain,
        "rc4_40",
        "UserRc40",
        "OwnerRc40",
        Permissions::PRINTABLE,
        |_doc, u, o, p| {
            EncryptionState::try_from(EncryptionVersion::V1 {
                document: _doc,
                owner_password: o,
                user_password: u,
                permissions: p,
            })
            .unwrap()
        },
    );
    verify_roundtrip("rc4_40", rc4_40, "UserRc40", "OwnerRc40", Permissions::PRINTABLE, None);

    // 2. RC4 128-bit (V2), distinct user/owner
    let rc4_128 = make_enc(
        &plain,
        "rc4_128",
        "UserRc128",
        "OwnerRc128",
        Permissions::PRINTABLE | Permissions::COPYABLE,
        |_doc, u, o, p| {
            EncryptionState::try_from(EncryptionVersion::V2 {
                document: _doc,
                owner_password: o,
                user_password: u,
                key_length: 128,
                permissions: p,
            })
            .unwrap()
        },
    );
    verify_roundtrip(
        "rc4_128",
        rc4_128,
        "UserRc128",
        "OwnerRc128",
        Permissions::PRINTABLE | Permissions::COPYABLE,
        None,
    );

    // 3. AES-128 (V4) with EncryptMetadata = false + real XMP Metadata stream
    let plain_with_xmp = add_xmp_metadata(&plain);
    let aes128_nometa = make_enc(
        &plain_with_xmp,
        "aes128_nometa",
        "UserAes128NM",
        "OwnerAes128NM",
        Permissions::PRINTABLE | Permissions::ANNOTABLE,
        |_doc, u, o, p| {
            let cf: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
            EncryptionState::try_from(EncryptionVersion::V4 {
                document: _doc,
                encrypt_metadata: false,
                crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: o,
                user_password: u,
                permissions: p,
            })
            .unwrap()
        },
    );
    verify_roundtrip(
        "aes128_nometa",
        aes128_nometa,
        "UserAes128NM",
        "OwnerAes128NM",
        Permissions::PRINTABLE | Permissions::ANNOTABLE,
        Some(false),
    );

    // 4. AES-256 (V5) with EncryptMetadata = false + real XMP Metadata stream
    let aes256_nometa = make_enc(
        &plain_with_xmp,
        "aes256_nometa",
        "UserAes256NM",
        "OwnerAes256NM",
        Permissions::PRINTABLE | Permissions::COPYABLE,
        |doc, u, o, p| {
            doc.version = "2.0".into();
            let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
            let fk = [0x77u8; 32];
            EncryptionState::try_from(EncryptionVersion::V5 {
                encrypt_metadata: false,
                crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                file_encryption_key: &fk,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: o,
                user_password: u,
                permissions: p,
            })
            .unwrap()
        },
    );
    verify_roundtrip(
        "aes256_nometa",
        aes256_nometa,
        "UserAes256NM",
        "OwnerAes256NM",
        Permissions::PRINTABLE | Permissions::COPYABLE,
        Some(false),
    );

    // 5. Encrypted PDF with /ObjStm + /XRef stream (both AES-128 and AES-256)
    for (tag, use_v5) in [("objstm_aes128", false), ("objstm_aes256", true)] {
        let bytes = build_encrypted_objstm_xref_pdf(
            &plain,
            use_v5,
            "ObjStmUser1",
            "ObjStmOwner1",
            Permissions::PRINTABLE,
        );
        assert!(bytes.windows(7).any(|w| w == b"/ObjStm"), "{tag} missing /ObjStm");
        assert!(bytes.windows(5).any(|w| w == b"/XRef"), "{tag} missing /XRef");
        verify_roundtrip(tag, bytes, "ObjStmUser1", "ObjStmOwner1", Permissions::PRINTABLE, None);
    }

    // 6. Vietnamese password with diacritics (AES-256 / V5 + set_doc_password)
    let vn_user = "MậtKhẩu123!";
    let vn_owner = "ChủSởHữu99!";
    let aes256_vn = make_enc(
        &plain,
        "aes256_vn",
        vn_user,
        vn_owner,
        Permissions::PRINTABLE | Permissions::COPYABLE,
        |doc, u, o, p| {
            doc.version = "2.0".into();
            let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
            let fk = [0x99u8; 32];
            EncryptionState::try_from(EncryptionVersion::V5 {
                encrypt_metadata: true,
                crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                file_encryption_key: &fk,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: o,
                user_password: u,
                permissions: p,
            })
            .unwrap()
        },
    );
    verify_roundtrip(
        "aes256_vn",
        aes256_vn,
        vn_user,
        vn_owner,
        Permissions::PRINTABLE | Permissions::COPYABLE,
        Some(true),
    );

    // Also test setting a Vietnamese password via set_doc_password -> must succeed and reopen with PDFium!
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("vn_set.pdf", plain.clone()).unwrap();
        mgr.set_doc_password(&info.doc_id, Some("MậtKhẩuTiếngViệt99!".into()))
            .expect("set_doc_password must support Vietnamese diacritics");
        mgr.add_page_annotation(
            &info.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.3,
                y: 0.3,
                contents: "VN pw note".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .expect("editing PDF with Vietnamese password must succeed");
        let saved = mgr.get_raw_bytes(&info.doc_id).unwrap();
        crate::pdfium_ffi::with_pdfium(|api| {
            assert!(
                crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved.clone(), Some("MatKhauTiengViet99!")).is_err(),
                "ASCII fallback must NOT open Vietnamese password PDF!"
            );
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(
                api,
                saved.clone(),
                Some("MậtKhẩuTiếngViệt99!"),
            )?;
            assert_eq!(d.page_count(), 1);
            Ok(())
        })
        .unwrap();
    }

    // 7. Unpreservable encryption (e.g. non-Standard security handler): must return Err and NOT modify doc
    {
        let mut doc = Document::load_mem(&plain).unwrap();
        let mut bad_enc = Dictionary::new();
        bad_enc.set(b"Filter", Object::Name(b"Adobe.PubSec".to_vec()));
        bad_enc.set(b"V", Object::Integer(4));
        bad_enc.set(b"R", Object::Integer(4));
        let eid = doc.add_object(Object::Dictionary(bad_enc));
        doc.trailer.set(b"Encrypt", Object::Reference(eid));
        let mut fake_pubsec = Vec::new();
        doc.save_to(&mut fake_pubsec).unwrap();
        let err = crate::security::decrypt_for_edit(&fake_pubsec, None);
        assert!(
            err.is_err(),
            "unsupported security handler must return Err instead of stripping protection"
        );
    }
}

#[test]
fn test_c1_signed_pdf_incremental_updates_preserve_signature() {
    let plain = build_plain_text_and_image_pdf();
    let pid = std::process::id();

    let sign_req = |label: &str, y: f32, with_png: bool| -> crate::SignPdfReq {
        let stamp_png_bytes = if with_png {
            let mut img = image::RgbaImage::from_pixel(40, 24, image::Rgba([20, 90, 210, 255]));
            for x in 4..36 {
                img.put_pixel(x, 12, image::Rgba([255, 255, 255, 255]));
            }
            let mut png = Vec::new();
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            Some(png)
        } else {
            None
        };
        crate::SignPdfReq {
            source: crate::types::SignCertSource::SelfSigned {
                common_name: label.to_string(),
            },
            page_index: 0,
            rect: NormRect { x: 0.58, y, w: 0.34, h: 0.11 },
            signer_label: label.to_string(),
            reason: "Approved".into(),
            location: "Hanoi".into(),
            stamp_png_bytes,
        }
    };

    // Create initial signed document
    let base_mgr = DocumentManager::new();
    let base_info = base_mgr.open_bytes("c1_base.pdf", plain).unwrap();
    base_mgr
        .sign_pdf(&base_info.doc_id, &sign_req("Signer One", 0.72, false))
        .unwrap();
    let signed1 = base_mgr.get_raw_bytes(&base_info.doc_id).unwrap();
    let sigs0 = base_mgr.verify_pdf_signatures(&base_info.doc_id).unwrap();
    assert_eq!(sigs0.len(), 1);
    assert!(sigs0[0].byte_range_valid && sigs0[0].crypto_valid && sigs0[0].covers_whole_document);

    // (a) Add annotation -> incremental, starts_with signed1, old sig valid, restorable
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("c1_annot.pdf", signed1.clone()).unwrap();
        mgr.add_page_annotation(
            &info.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.2,
                y: 0.2,
                contents: "Post-sign note".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap();
        let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert!(
            after.starts_with(&signed1),
            "add_page_annotation on signed PDF must be an exact incremental append"
        );
        let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
        let rev_end = sigs[0].signed_revision_end.expect("signed_revision_end");
        assert_eq!(rev_end, signed1.len());
        let restored = std::env::temp_dir().join(format!("rustpdf_c1_annot_restored_{pid}.pdf"));
        mgr.restore_signed_revision(&info.doc_id, rev_end, restored.to_str().unwrap())
            .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), signed1);
        let _ = std::fs::remove_file(&restored);
    }

    // (b) Edit content (add_text_object) -> incremental, starts_with signed1, old sig valid, restorable
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("c1_edit.pdf", signed1.clone()).unwrap();
        mgr.add_text_object(
            &info.doc_id,
            0,
            "Added after sign",
            0.1,
            0.6,
            "Arial",
            false,
            false,
            12.0,
            [0, 0, 0, 255],
        )
        .unwrap();
        let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert!(
            after.starts_with(&signed1),
            "add_text_object on signed PDF must be an exact incremental append"
        );
        let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
        let rev_end = sigs[0].signed_revision_end.expect("signed_revision_end");
        assert_eq!(rev_end, signed1.len());
    }

    // (c) Update metadata -> incremental, starts_with signed1, metadata updated, old sig valid
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("c1_meta.pdf", signed1.clone()).unwrap();
        mgr.set_doc_metadata(
            &info.doc_id,
            &crate::PdfMetadataUpdate {
                title: "Incremental Signed Title".into(),
                author: "Incremental Author".into(),
                subject: "Sub".into(),
                keywords: "k1".into(),
            },
        )
        .unwrap();
        let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert!(
            after.starts_with(&signed1),
            "set_doc_metadata on signed PDF must be an exact incremental append"
        );
        let meta = mgr.get_doc_metadata(&info.doc_id).unwrap();
        assert_eq!(meta.title, "Incremental Signed Title");
        assert_eq!(meta.author, "Incremental Author");
        let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(
            sigs[0].byte_range_valid && sigs[0].crypto_valid,
            "old signature broken by set_doc_metadata: {:?}",
            sigs[0]
        );
        let rev_end = sigs[0].signed_revision_end.expect("signed_revision_end");
        let restored = std::env::temp_dir().join(format!("rustpdf_c1_meta_restored_{pid}.pdf"));
        mgr.restore_signed_revision(&info.doc_id, rev_end, restored.to_str().unwrap())
            .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), signed1);
        let _ = std::fs::remove_file(&restored);
    }

    // (d) Sign a second time (with stamp image) -> incremental, starts_with signed1, BOTH sigs valid
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("c1_sign2.pdf", signed1.clone()).unwrap();
        mgr.sign_pdf(&info.doc_id, &sign_req("Signer Two", 0.85, true))
            .unwrap();
        let signed2 = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert!(
            signed2.starts_with(&signed1),
            "second sign_pdf must be an exact incremental append onto signed1"
        );
        let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs.len(), 2, "expected 2 signatures, got {:?}", sigs);
        assert!(
            sigs[0].byte_range_valid && sigs[0].crypto_valid,
            "signature 1 invalid after 2nd signing: {:?}",
            sigs[0]
        );
        assert_eq!(
            sigs[0].subsequent_changes, "subsequent_signatures",
            "signature 1 should report subsequent_signatures, got {:?}",
            sigs[0]
        );
        assert!(
            sigs[1].byte_range_valid && sigs[1].crypto_valid && sigs[1].covers_whole_document,
            "signature 2 invalid: {:?}",
            sigs[1]
        );
        let rev_end = sigs[0].signed_revision_end.expect("sig1 signed_revision_end");
        assert_eq!(rev_end, signed1.len());
        let restored = std::env::temp_dir().join(format!("rustpdf_c1_sign2_restored_{pid}.pdf"));
        mgr.restore_signed_revision(&info.doc_id, rev_end, restored.to_str().unwrap())
            .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), signed1);
        let _ = std::fs::remove_file(&restored);

        // Verify signature 2's visual /AP appearance actually renders non-white pixels inside its rect!
        let (bw, bh, bgra) = crate::pdfium_ffi::with_pdfium(|api| {
            let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(api, signed2.clone(), None)?;
            crate::render::render_page_bgra(api, &doc, 0, 1.0, 2048)
        })
        .unwrap();
        let x0 = (0.58 * bw as f32) as u32;
        let x1 = ((0.58 + 0.34) * bw as f32).min(bw as f32) as u32;
        let y0 = (0.85 * bh as f32) as u32;
        let y1 = ((0.85 + 0.11) * bh as f32).min(bh as f32) as u32;
        let mut non_white = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let o = ((y * bw + x) * 4) as usize;
                if bgra[o] < 240 || bgra[o + 1] < 240 || bgra[o + 2] < 240 {
                    non_white += 1;
                }
            }
        }
        assert!(
            non_white > 100,
            "2nd signature visual /AP stamp did not render visible pixels ({non_white})"
        );
    }

    // (e) Compress & Redact still rewrite full file as before
    {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("c1_compress.pdf", signed1.clone()).unwrap();
        mgr.compress_pdf(&info.doc_id, crate::CompressPreset::Strong).unwrap();
        let info2 = mgr.open_bytes("c1_redact.pdf", signed1.clone()).unwrap();
        mgr.apply_redactions(
            &info2.doc_id,
            0,
            &[NormRect { x: 0.08, y: 0.12, w: 0.40, h: 0.08 }],
            [0, 0, 0, 255],
        )
        .unwrap();
        let txt = mgr.extract_page_text(&info2.doc_id, 0).unwrap();
        assert!(!txt.contains("SECRET_TEXT"));
    }
}

#[test]
fn test_c2_signed_and_protected_pdf_incremental_updates() {
    let plain = build_plain_text_and_image_pdf();
    let pid = std::process::id();

    let sign_req = |label: &str, y: f32| crate::SignPdfReq {
        source: crate::types::SignCertSource::SelfSigned {
            common_name: label.to_string(),
        },
        page_index: 0,
        rect: NormRect { x: 0.58, y, w: 0.34, h: 0.11 },
        signer_label: label.to_string(),
        reason: "Protected Sign".into(),
        location: "VN".into(),
        stamp_png_bytes: None,
    };

    for kind in ProtKind::ALL {
        let enc = encrypt_for_test(&plain, kind);
        let p = std::env::temp_dir().join(format!("rustpdf_c2_{pid}_{kind:?}.pdf"));
        std::fs::write(&p, &enc).unwrap();

        let base_mgr = DocumentManager::new();
        let base_info = base_mgr
            .open_pdf(p.to_str().unwrap(), kind.user_pw().map(str::to_string))
            .unwrap();
        base_mgr
            .sign_pdf(&base_info.doc_id, &sign_req("Protected Signer 1", 0.72))
            .unwrap();
        let signed1 = base_mgr.get_raw_bytes(&base_info.doc_id).unwrap();
        assert_protection_preserved(&signed1, kind, "c2_signed1");
        let sigs0 = base_mgr.verify_pdf_signatures(&base_info.doc_id).unwrap();
        assert_eq!(sigs0.len(), 1);
        assert!(sigs0[0].byte_range_valid && sigs0[0].crypto_valid);

        let p_signed = std::env::temp_dir().join(format!("rustpdf_c2_s1_{pid}_{kind:?}.pdf"));
        std::fs::write(&p_signed, &signed1).unwrap();

        // (a) Add annotation via PDFium direct incremental save (no decrypt/re-encrypt!)
        {
            let mgr = DocumentManager::new();
            let info = mgr
                .open_pdf(p_signed.to_str().unwrap(), kind.user_pw().map(str::to_string))
                .unwrap();
            mgr.add_page_annotation(
                &info.doc_id,
                0,
                &crate::CreateAnnotationReq::Note {
                    x: 0.25,
                    y: 0.25,
                    contents: "Protected incremental note".into(),
                    color_rgba: [255, 220, 0, 255],
                },
            )
            .unwrap_or_else(|e| panic!("c2 annot ({kind:?}): {e}"));
            let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
            assert!(
                after.starts_with(&signed1),
                "c2 ({kind:?}): add_page_annotation must preserve exact signed1 byte prefix"
            );
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(sigs.len(), 1);
            assert!(
                sigs[0].byte_range_valid && sigs[0].crypto_valid,
                "c2 ({kind:?}): signature 1 broken by add_page_annotation: {:?}",
                sigs[0]
            );
            assert_protection_preserved(&after, kind, "c2_annot_after");
            let rev_end = sigs[0].signed_revision_end.expect("signed_revision_end");
            let restored = std::env::temp_dir().join(format!("rustpdf_c2_rest_{pid}_{kind:?}.pdf"));
            mgr.restore_signed_revision(&info.doc_id, rev_end, restored.to_str().unwrap())
                .unwrap();
            assert_eq!(std::fs::read(&restored).unwrap(), signed1);
            let _ = std::fs::remove_file(&restored);
        }

        // (b) Edit text via PDFium direct incremental save
        {
            let mgr = DocumentManager::new();
            let info = mgr
                .open_pdf(p_signed.to_str().unwrap(), kind.user_pw().map(str::to_string))
                .unwrap();
            mgr.add_text_object(
                &info.doc_id,
                0,
                "Protected edit",
                0.1,
                0.6,
                "Arial",
                false,
                false,
                12.0,
                [0, 0, 0, 255],
            )
            .unwrap_or_else(|e| panic!("c2 add_text ({kind:?}): {e}"));
            let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
            assert!(
                after.starts_with(&signed1),
                "c2 ({kind:?}): add_text_object must preserve exact signed1 byte prefix"
            );
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(sigs.len(), 1);
            assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
            assert_protection_preserved(&after, kind, "c2_text_after");
        }

        // (c) Update metadata incrementally on signed+protected PDF
        {
            let mgr = DocumentManager::new();
            let info = mgr
                .open_pdf(p_signed.to_str().unwrap(), kind.user_pw().map(str::to_string))
                .unwrap();
            mgr.set_doc_metadata(
                &info.doc_id,
                &crate::PdfMetadataUpdate {
                    title: "Protected Signed Meta".into(),
                    author: "Auth".into(),
                    subject: "".into(),
                    keywords: "".into(),
                },
            )
            .unwrap_or_else(|e| panic!("c2 set_doc_metadata ({kind:?}): {e}"));
            let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
            assert!(
                after.starts_with(&signed1),
                "c2 ({kind:?}): set_doc_metadata must preserve exact signed1 byte prefix"
            );
            assert_eq!(mgr.get_doc_metadata(&info.doc_id).unwrap().title, "Protected Signed Meta");
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(sigs.len(), 1);
            assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
            assert_protection_preserved(&after, kind, "c2_meta_after");
        }

        // (d) Sign a 2nd time on signed+protected PDF -> incremental, BOTH sigs valid, protection preserved
        {
            let mgr = DocumentManager::new();
            let info = mgr
                .open_pdf(p_signed.to_str().unwrap(), kind.user_pw().map(str::to_string))
                .unwrap();
            mgr.sign_pdf(&info.doc_id, &sign_req("Protected Signer 2", 0.85))
                .unwrap_or_else(|e| panic!("c2 2nd sign ({kind:?}): {e}"));
            let signed2 = mgr.get_raw_bytes(&info.doc_id).unwrap();
            assert!(
                signed2.starts_with(&signed1),
                "c2 ({kind:?}): 2nd sign_pdf must preserve exact signed1 byte prefix"
            );
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(sigs.len(), 2, "c2 ({kind:?}): expected 2 sigs");
            assert!(
                sigs[0].byte_range_valid && sigs[0].crypto_valid,
                "c2 ({kind:?}): sig 1 invalid after 2nd sign: {:?}",
                sigs[0]
            );
            assert_eq!(
                sigs[0].subsequent_changes, "subsequent_signatures",
                "c2 ({kind:?}): sig 1 should report subsequent_signatures: {:?}",
                sigs[0]
            );
            assert!(
                sigs[1].byte_range_valid && sigs[1].crypto_valid && sigs[1].covers_whole_document,
                "c2 ({kind:?}): sig 2 invalid: {:?}",
                sigs[1]
            );
            assert_protection_preserved(&signed2, kind, "c2_sign2_after");
        }

        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&p_signed);
    }

    // (e) Failure safety (C.2): when incremental signing cannot proceed on a signed+protected PDF
    // (e.g. missing/unreadable xref chain), sign_pdf must return Err and leave the document and
    // existing signature completely intact.
    {
        let enc = encrypt_for_test(&plain, ProtKind::Aes128User);
        let p = std::env::temp_dir().join(format!("rustpdf_c2_fail_{pid}.pdf"));
        std::fs::write(&p, &enc).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(p.to_str().unwrap(), ProtKind::Aes128User.user_pw().map(str::to_string))
            .unwrap();
        mgr.sign_pdf(&info.doc_id, &sign_req("Protected Signer Base", 0.72))
            .unwrap();
        let signed1 = mgr.get_raw_bytes(&info.doc_id).unwrap();

        // Calling sign_pdf_bytes_incremental with wrong password must error cleanly
        let err = crate::pdfium_ffi::with_pdfium(|api| {
            crate::signing::sign_pdf_bytes_incremental(
                api,
                &signed1,
                &sign_req("Should Fail", 0.85),
                Some("WrongPw"),
            )
        });
        assert!(err.is_err(), "incremental sign with invalid credentials must fail");

        // Corrupt session's stored password to simulate unpreservable encryption state in lopdf
        // while keeping bytes intact -> mgr.sign_pdf must error and NOT modify s.bytes!
        let rev_before = mgr.get_doc_info(&info.doc_id).unwrap().revision;
        {
            let mut guard = mgr.sessions.lock().unwrap();
            let s = guard.get_mut(&info.doc_id).unwrap();
            s.password = Some("CorruptedSessionPw".into());
        }
        let res = mgr.sign_pdf(&info.doc_id, &sign_req("Should Not Break Sig1", 0.85));
        assert!(res.is_err(), "sign_pdf must error when incremental encrypted save fails");
        assert_eq!(
            mgr.get_raw_bytes(&info.doc_id).unwrap(),
            signed1,
            "failed sign_pdf must not alter document bytes"
        );
        assert_eq!(
            mgr.get_doc_info(&info.doc_id).unwrap().revision,
            rev_before,
            "failed sign_pdf must not bump revision"
        );
        // Restore session password and confirm original signature is still 100% valid
        {
            let mut guard = mgr.sessions.lock().unwrap();
            let s = guard.get_mut(&info.doc_id).unwrap();
            s.password = ProtKind::Aes128User.user_pw().map(str::to_string);
        }
        let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
        let _ = std::fs::remove_file(&p);
    }
}

#[cfg(windows)]
#[test]
fn test_d_atomic_save_preserves_original_and_handles_edge_cases() {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;

    let pid = std::process::id();
    let base_dir = std::env::temp_dir().join(format!("rustpdf_d_atomic_{pid}"));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let mgr = DocumentManager::new();
    let info1 = mgr.create_blank_pdf(595.28, 841.89).unwrap();
    mgr.add_text_object(
        &info1.doc_id, 0, "ORIGINAL_V1_CONTENT", 0.1, 0.2, "Arial", false, false, 14.0, [0, 0, 0, 255],
    )
    .unwrap();
    let v1_bytes = mgr.get_raw_bytes(&info1.doc_id).unwrap();

    let info2 = mgr.create_blank_pdf(595.28, 841.89).unwrap();
    mgr.add_text_object(
        &info2.doc_id, 0, "UPDATED_V2_CONTENT_LONGER", 0.1, 0.2, "Arial", false, false, 14.0, [0, 0, 0, 255],
    )
    .unwrap();
    let v2_bytes = mgr.get_raw_bytes(&info2.doc_id).unwrap();
    assert_ne!(v1_bytes, v2_bytes);

    let count_dir_entries = |dir: &std::path::Path| -> usize {
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).count()
    };

    // 1. Atomic replacement proof (not in-place truncation!) + attribute preservation (ReplaceFileW)
    {
        let sub = base_dir.join("replace");
        std::fs::create_dir_all(&sub).unwrap();
        let target = sub.join("doc.pdf");
        mgr.save_doc(&info1.doc_id, Some(target.to_str().unwrap())).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), v1_bytes);
        assert_eq!(count_dir_entries(&sub), 1, "temp file leaked after creating new file");

        // Set FILE_ATTRIBUTE_HIDDEN on target to verify ReplaceFileW preserves file attributes.
        unsafe extern "system" {
            fn GetFileAttributesW(lpFileName: *const u16) -> u32;
            fn SetFileAttributesW(lpFileName: *const u16, dwFileAttributes: u32) -> i32;
        }
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        let wide: Vec<u16> = target
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let orig_attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        assert_ne!(orig_attrs, u32::MAX);
        assert_ne!(
            unsafe { SetFileAttributesW(wide.as_ptr(), orig_attrs | FILE_ATTRIBUTE_HIDDEN) },
            0
        );

        // Hold an open reader handle with full sharing (FILE_SHARE_READ|WRITE|DELETE = 7).
        // With std::fs::write (in-place truncation), this handle immediately sees v2_bytes;
        // with atomic ReplaceFileW, this open handle continues reading v1_bytes untouched!
        let mut old_handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(7)
            .open(&target)
            .unwrap();

        mgr.save_doc(&info2.doc_id, Some(target.to_str().unwrap())).unwrap();
        assert_eq!(count_dir_entries(&sub), 1, "temp file leaked after atomic overwrite");

        // Opening target by path must return v2_bytes
        assert_eq!(std::fs::read(&target).unwrap(), v2_bytes);

        // The existing open handle MUST still see v1_bytes (proving no in-place truncation!)
        old_handle.seek(SeekFrom::Start(0)).unwrap();
        let mut from_old_handle = Vec::new();
        old_handle.read_to_end(&mut from_old_handle).unwrap();
        assert!(
            from_old_handle == v1_bytes,
            "save_doc truncated/overwrote the original file in place instead of replacing atomically!"
        );
        drop(old_handle);

        // FILE_ATTRIBUTE_HIDDEN must have been preserved by ReplaceFileW
        let new_attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        assert_ne!(
            new_attrs & FILE_ATTRIBUTE_HIDDEN,
            0,
            "ReplaceFileW must preserve original file attributes (HIDDEN)"
        );
    }

    // 2. Read-only target: must return Err with (os error 5), keep original bytes, leave no temp files
    {
        let sub = base_dir.join("readonly");
        std::fs::create_dir_all(&sub).unwrap();
        let target = sub.join("locked_ro.pdf");
        std::fs::write(&target, &v1_bytes).unwrap();
        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&target, perms).unwrap();

        let err = mgr
            .save_doc(&info2.doc_id, Some(target.to_str().unwrap()))
            .expect_err("saving over a read-only file must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("(os error 5)"),
            "read-only save error must preserve (os error 5) for formatUserError, got: {msg}"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            v1_bytes,
            "read-only original file must remain intact"
        );
        assert_eq!(count_dir_entries(&sub), 1, "temp file leaked after read-only failure");

        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&target, perms).unwrap();
    }

    // 3. Target held open by another app (share_mode 0 and share_mode 1 = FILE_SHARE_READ only):
    //    must return Err with (os error 32), keep original bytes, leave no temp files
    for (tag, share) in [("exclusive", 0u32), ("read_shared", 1u32)] {
        let sub = base_dir.join(format!("busy_{tag}"));
        std::fs::create_dir_all(&sub).unwrap();
        let target = sub.join("busy.pdf");
        std::fs::write(&target, &v1_bytes).unwrap();

        let _holder = std::fs::OpenOptions::new()
            .read(true)
            .write(share == 0)
            .share_mode(share)
            .open(&target)
            .unwrap();

        let err = mgr
            .save_doc(&info2.doc_id, Some(target.to_str().unwrap()))
            .expect_err("saving over a locked file must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("(os error 32)") || msg.contains("(os error 33)"),
            "locked ({tag}) save error must preserve (os error 32/33) for formatUserError, got: {msg}"
        );
        assert_eq!(count_dir_entries(&sub), 1, "temp file leaked after locked ({tag}) failure");
        drop(_holder);
        assert_eq!(
            std::fs::read(&target).unwrap(),
            v1_bytes,
            "locked ({tag}) original file must remain completely intact"
        );
    }

    // 4. Long path (> 260 chars): creating new file AND overwriting existing file must succeed
    {
        let mut long_dir = base_dir.clone();
        while long_dir.to_string_lossy().len() < 265 {
            long_dir = long_dir.join("segment_1234567890_abcdef");
        }
        // Create deep directories using extended path prefix
        let ext_long_dir = format!(r"\\?\{}", long_dir.to_string_lossy());
        std::fs::create_dir_all(&ext_long_dir).unwrap();
        let long_target = long_dir.join("very_long_output_document_name.pdf");
        assert!(
            long_target.to_string_lossy().len() > 270,
            "expected path > 270 chars, got {}",
            long_target.to_string_lossy().len()
        );

        // Save new file at long path (passed WITHOUT \\?\ prefix, as real callers do!)
        mgr.save_doc(&info1.doc_id, Some(long_target.to_str().unwrap()))
            .expect("atomic save must create new file at >260 char long path");
        let ext_long_target = format!(r"\\?\{}", long_target.to_string_lossy());
        assert_eq!(std::fs::read(&ext_long_target).unwrap(), v1_bytes);
        assert_eq!(
            count_dir_entries(std::path::Path::new(&ext_long_dir)),
            1,
            "temp file leaked at long path after create"
        );

        // Overwrite existing file at long path
        mgr.save_doc(&info2.doc_id, Some(long_target.to_str().unwrap()))
            .expect("atomic save must overwrite existing file at >260 char long path");
        assert_eq!(std::fs::read(&ext_long_target).unwrap(), v2_bytes);
        assert_eq!(
            count_dir_entries(std::path::Path::new(&ext_long_dir)),
            1,
            "temp file leaked at long path after overwrite"
        );
    }

    // 5. Missing parent directory preserves (os error 3), and other PDF write ops (save_doc_variant,
    //    extract_pages_to_file) share the same atomic writer.
    {
        let missing = base_dir.join("does_not_exist_dir").join("out.pdf");
        let err = mgr
            .save_doc(&info2.doc_id, Some(missing.to_str().unwrap()))
            .expect_err("saving into missing directory must fail");
        assert!(
            err.to_string().contains("(os error 3)"),
            "missing dir error must preserve (os error 3), got: {}",
            err
        );

        let sub = base_dir.join("other_ops");
        std::fs::create_dir_all(&sub).unwrap();
        let ro_target = sub.join("ro_variant.pdf");
        std::fs::write(&ro_target, &v1_bytes).unwrap();
        let mut perms = std::fs::metadata(&ro_target).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro_target, perms).unwrap();

        let err_var = mgr
            .save_doc_variant(&info2.doc_id, ro_target.to_str().unwrap(), false, None, None)
            .expect_err("save_doc_variant over read-only must fail");
        assert!(err_var.to_string().contains("(os error 5)"));
        let err_ext = mgr
            .extract_pages_to_file(&info2.doc_id, &[0], ro_target.to_str().unwrap())
            .expect_err("extract_pages_to_file over read-only must fail");
        assert!(err_ext.to_string().contains("(os error 5)"));
        assert_eq!(std::fs::read(&ro_target).unwrap(), v1_bytes);
        assert_eq!(count_dir_entries(&sub), 1);

        let mut perms = std::fs::metadata(&ro_target).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&ro_target, perms).unwrap();
    }

    // Cleanup using extended prefix in case long path exists
    let ext_base = format!(r"\\?\{}", base_dir.to_string_lossy());
    let _ = std::fs::remove_dir_all(&ext_base);
}

#[cfg(windows)]
#[test]
fn test_l3_1_atomic_save_share_rw_without_delete_and_symlink() {
    use std::os::windows::fs::OpenOptionsExt;

    let pid = std::process::id();
    let base_dir = std::env::temp_dir().join(format!("rustpdf_l3_1_{pid}"));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let v1 = b"%PDF-1.4\n% old version payload 1111111111111111\n%%EOF\n".to_vec();
    let v2 = b"%PDF-1.4\n% new version payload 22222222222222222222222\n%%EOF\n".to_vec();

    // 1. Target held open with FILE_SHARE_READ | FILE_SHARE_WRITE (3), WITHOUT FILE_SHARE_DELETE:
    //    ReplaceFileW cannot replace it, so atomic_write_file must fall back to synced direct write
    //    and succeed (matching 1.0.1 behaviour) with no leaked temp files.
    {
        let sub = base_dir.join("share_rw");
        std::fs::create_dir_all(&sub).unwrap();
        let target = sub.join("shared_rw.pdf");
        std::fs::write(&target, &v1).unwrap();

        let _holder = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE (no FILE_SHARE_DELETE)
            .open(&target)
            .unwrap();

        crate::atomic_write_file(&target, &v2)
            .expect("atomic_write_file must succeed when target is opened with READ|WRITE share (no DELETE)");
        drop(_holder);

        assert_eq!(std::fs::read(&target).unwrap(), v2);
        let entries: Vec<_> = std::fs::read_dir(&sub).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(entries.len(), 1, "temp/bak file leaked after direct-write fallback: {:?}", entries);
    }

    // 2. Symlink target: must write into the real target file, keeping the symlink intact as a symlink.
    {
        let real_dir = base_dir.join("real_dir");
        let link_dir = base_dir.join("link_dir");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::create_dir_all(&link_dir).unwrap();
        let real_file = real_dir.join("actual.pdf");
        let link_file = link_dir.join("pointer.pdf");
        std::fs::write(&real_file, &v1).unwrap();

        match std::os::windows::fs::symlink_file(&real_file, &link_file) {
            Ok(()) => {
                crate::atomic_write_file(&link_file, &v2)
                    .expect("atomic_write_file through symlink must succeed");
                let link_meta = std::fs::symlink_metadata(&link_file).unwrap();
                assert!(
                    link_meta.file_type().is_symlink(),
                    "atomic_write_file replaced symlink with a regular file!"
                );
                assert_eq!(
                    std::fs::read(&real_file).unwrap(),
                    v2,
                    "real target behind symlink did not receive updated content"
                );
                assert_eq!(std::fs::read(&link_file).unwrap(), v2);
                let real_entries = std::fs::read_dir(&real_dir).unwrap().count();
                let link_entries = std::fs::read_dir(&link_dir).unwrap().count();
                assert_eq!(real_entries, 1, "temp/bak leaked in real_dir");
                assert_eq!(link_entries, 1, "temp/bak leaked in link_dir");
            }
            Err(e) if e.raw_os_error() == Some(1314) => {
                // ERROR_PRIVILEGE_NOT_HELD: non-elevated Windows without Developer Mode;
                // symlink resolution logic is still exercised by unit tests in atomic_io.rs.
                eprintln!("note: symlink_file skipped (ERROR_PRIVILEGE_NOT_HELD 1314)");
            }
            Err(e) => panic!("unexpected symlink_file error: {e}"),
        }
    }

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[test]
fn test_l3_2_redaction_no_false_rejects_and_preserves_inline_images_and_binary_strings() {
    use lopdf::{Dictionary, Document, Object, Stream};

    // 1. PDF with malformed xref / invalid header offset that lopdf::Document::load_mem rejects
    //    but PDFium repairs and opens fine -> redaction on plain text must SUCCEED (not false-reject!).
    {
        let mgr = DocumentManager::new();
        let info = mgr.create_blank_pdf(595.28, 841.89).unwrap();
        mgr.add_text_object(
            &info.doc_id, 0, "SECRET_REPAIRABLE", 0.10, 0.15, "Arial", false, false, 14.0, [0, 0, 0, 255],
        )
        .unwrap();
        mgr.add_text_object(
            &info.doc_id, 0, "KEEP_ME", 0.10, 0.35, "Arial", false, false, 14.0, [0, 0, 0, 255],
        )
        .unwrap();
        let raw = mgr.get_raw_bytes(&info.doc_id).unwrap();

        // 1a. Slightly broken xref (corrupted xref keyword + startxref) that PDFium repairs
        //     must still redact cleanly instead of failing in lopdf.
        let mut broken = raw.clone();
        if let Some(pos) = broken.windows(9).rposition(|w| w == b"startxref") {
            broken.truncate(pos);
            broken.extend_from_slice(b"startxref\n999999999\n%%EOF\n");
        }
        if let Some(pos) = broken.windows(5).rposition(|w| w == b"\nxref") {
            broken[pos + 1..pos + 5].copy_from_slice(b"xXXX");
        }
        {
            let m_brk = DocumentManager::new();
            let i_brk = m_brk.open_bytes("broken_xref.pdf", broken).unwrap();
            m_brk
                .apply_redactions(
                    &i_brk.doc_id,
                    0,
                    &[NormRect { x: 0.08, y: 0.12, w: 0.35, h: 0.08 }],
                    [0, 0, 0, 255],
                )
                .expect("redaction on PDFium-repairable broken-xref PDF must succeed");
            let txt = m_brk.extract_page_text(&i_brk.doc_id, 0).unwrap();
            assert!(!txt.contains("SECRET_REPAIRABLE"));
            assert!(txt.contains("KEEP_ME"));
        }
        // Force Content::decode failure on a non-ScanClean page that has an ordinary Image XObject:
        // PDFium renders & redacts it fine, while lopdf Content::decode fails on broken inline image!
        let mut doc_bi = Document::load_mem(&raw).unwrap();
        let page_id = *doc_bi.get_pages().get(&1).unwrap();
        // Attach an ordinary (non-ScanClean) 2x2 Image XObject so `xobjs` is non-empty!
        let mut img_d = Dictionary::new();
        img_d.set("Type", "XObject");
        img_d.set("Subtype", "Image");
        img_d.set("Width", 2i64);
        img_d.set("Height", 2i64);
        img_d.set("ColorSpace", "DeviceGray");
        img_d.set("BitsPerComponent", 8i64);
        let img_id = doc_bi.add_object(Object::Stream(Stream::new(img_d, vec![200u8; 4])));
        let res_obj = doc_bi
            .get_dictionary(page_id)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .clone();
        match res_obj {
            Object::Reference(rid) => {
                let mut xd = Dictionary::new();
                xd.set("NormalImg", Object::Reference(img_id));
                doc_bi.get_dictionary_mut(rid).unwrap().set("XObject", Object::Dictionary(xd));
            }
            Object::Dictionary(mut rd) => {
                let mut xd = Dictionary::new();
                xd.set("NormalImg", Object::Reference(img_id));
                rd.set("XObject", Object::Dictionary(xd));
                doc_bi.get_dictionary_mut(page_id).unwrap().set("Resources", Object::Dictionary(rd));
            }
            _ => panic!("unexpected /Resources"),
        }
        // Append an inline image with compressed/unusual BI syntax that breaks lopdf::Content::decode
        // (no whitespace before EI or truncated BI) while PDFium still handles the page text!
        let mut content = doc_bi.get_page_content(page_id);
        content.extend_from_slice(
            b"\nq 10 0 0 10 400 400 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /Fl ID \x78\x9c\x63\x60\x00\x00\x00\x03\x00\x01EI Q\n",
        );
        // Verify lopdf::content::Content::decode actually fails on this content stream!
        assert!(
            lopdf::content::Content::decode(&content).is_err(),
            "fixture must trigger lopdf Content::decode failure"
        );
        let cid = doc_bi.add_object(Object::Stream(Stream::new(Dictionary::new(), content)));
        doc_bi.get_dictionary_mut(page_id).unwrap().set("Contents", Object::Reference(cid));
        let mut pdf_with_bi = Vec::new();
        doc_bi.save_to(&mut pdf_with_bi).unwrap();

        let mgr2 = DocumentManager::new();
        let info2 = mgr2.open_bytes("bi_page.pdf", pdf_with_bi).unwrap();
        mgr2.apply_redactions(
            &info2.doc_id,
            0,
            &[NormRect { x: 0.08, y: 0.12, w: 0.25, h: 0.08 }],
            [0, 0, 0, 255],
        )
        .expect("redaction on non-ScanClean page with BI/ID/EI must NOT be rejected!");
        let txt = mgr2.extract_page_text(&info2.doc_id, 0).unwrap();
        assert!(!txt.contains("SECRET_REPAIRABLE"), "secret text survived: {txt:?}");
        assert!(txt.contains("KEEP_ME"), "safe text lost: {txt:?}");

        // Also test direct scrub_scan_clean_forms_by_raw_match on garbage bytes:
        // must return Ok((None, empty)), NOT Err!
        let dummy_hit = crate::redact::ScanCleanFormHit {
            matrix: [360.0, 0.0, 0.0, 360.0, 0.0, 0.0],
            child_raw_streams: vec![vec![1, 2, 3]],
        };
        let (sc_opt, sigs) = crate::redact::scrub_scan_clean_forms_by_raw_match(
            b"not a valid pdf for lopdf",
            0,
            &[[0.0, 0.0, 100.0, 100.0]],
            [0, 0, 0, 255],
            &[dummy_hit],
        )
        .expect("Document::load_mem failure must return Ok((None, empty))");
        assert!(sc_opt.is_none() && sigs.is_empty());
    }

    // 2. Page WITH a Scan Clean Form + valid inline image (BI/ID/EI) + binary string payload:
    //    scrubbing the Scan Clean Form must NOT alter `/Contents` by even a single byte!
    {
        let single = build_two_corner_scan_clean_pdf();
        let mut doc = Document::load_mem(&single).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let mut content = doc.get_page_content(page_id);
        let inline_pixels: [u8; 6] = [0x10, 0x20, 0x30, 0x80, 0xFE, 0x05];
        content.extend_from_slice(b"\nq 20 0 0 20 260 20 cm BI /W 2 /H 1 /CS /RGB /BPC 8 ID ");
        content.extend_from_slice(&inline_pixels);
        content.extend_from_slice(b"\nEI Q\n");
        content.extend_from_slice(
            b"/BinTag <</Payload <00010D0A28295C80FF> /LitPayload (\\000\\001\\r\\n\\(\\)\\\\\\200\\377)>> BDC EMC\n",
        );
        let orig_content = content.clone();
        let cid = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), content)));
        doc.get_dictionary_mut(page_id).unwrap().set("Contents", Object::Reference(cid));
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let pdf_boxes = [[36.0, 234.0, 126.0, 324.0]];
        let (hits, _) = crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.clone(), None)?;
            crate::redact::collect_overlapping_forms_via_pdfium(api, &d, 0, &pdf_boxes)
        })
        .unwrap();
        assert_eq!(hits.len(), 1);

        let (scrubbed_opt, sigs) = crate::redact::scrub_scan_clean_forms_by_raw_match(
            &bytes,
            0,
            &pdf_boxes,
            [0, 0, 0, 255],
            &hits,
        )
        .expect("scrubbing Scan Clean Form with BI and binary string must succeed");
        assert_eq!(sigs.len(), 1);
        let scrubbed_bytes = scrubbed_opt.expect("scrubbed PDF bytes");

        let out_doc = Document::load_mem(&scrubbed_bytes).unwrap();
        let out_pid = *out_doc.get_pages().get(&1).unwrap();
        let out_cid = out_doc.get_page_contents(out_pid)[0];
        let Object::Stream(out_cs) = out_doc.get_object(out_cid).unwrap() else { panic!() };
        assert_eq!(
            out_cs.content, orig_content,
            "page /Contents stream must stay byte-for-byte identical when scrubbing Scan Clean Form!"
        );
    }

    // 3. Page WITH a Scan Clean Form under the redaction box AND a compressed inline image `/F /Fl`
    //    (which lopdf cannot decode): because `/Contents` is NEVER decoded/rewritten, scrubbing MUST
    //    succeed while keeping `/Contents` byte-for-byte identical!
    {
        let single = build_two_corner_scan_clean_pdf();
        let mut doc = Document::load_mem(&single).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let mut content = doc.get_page_content(page_id);
        content.extend_from_slice(
            b"\nq 20 0 0 20 260 20 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /Fl ID \x78\x9c\x63\x60\x00\x00\x00\x03\x00\x01 EI Q\n",
        );
        let orig_content = content.clone();
        let cid = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), content)));
        doc.get_dictionary_mut(page_id).unwrap().set("Contents", Object::Reference(cid));
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let pdf_boxes = [[36.0, 234.0, 126.0, 324.0]];
        let (hits, _) = crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.clone(), None)?;
            crate::redact::collect_overlapping_forms_via_pdfium(api, &d, 0, &pdf_boxes)
        })
        .unwrap();
        let (scrubbed_opt, sigs) = crate::redact::scrub_scan_clean_forms_by_raw_match(
            &bytes,
            0,
            &pdf_boxes,
            [0, 0, 0, 255],
            &hits,
        )
        .expect("scrubbing Scan Clean Form with compressed BI must succeed without rewriting /Contents!");
        assert_eq!(sigs.len(), 1);
        let out_doc = Document::load_mem(&scrubbed_opt.unwrap()).unwrap();
        let out_pid = *out_doc.get_pages().get(&1).unwrap();
        let out_cid = out_doc.get_page_contents(out_pid)[0];
        let Object::Stream(out_cs) = out_doc.get_object(out_cid).unwrap() else { panic!() };
        assert_eq!(out_cs.content, orig_content);
    }
}

/// Checks whether `needle` (ASCII, UTF-16BE, or hex-encoded inside a content stream) appears
/// anywhere in `pdf_bytes` or inside any indirect object / decompressed stream of `pdf_bytes`.
fn pdf_contains_secret_string(pdf_bytes: &[u8], needle: &str) -> bool {
    let ascii = needle.as_bytes();
    let mut utf16be = Vec::with_capacity(needle.len() * 2);
    for u in needle.encode_utf16() {
        utf16be.extend_from_slice(&u.to_be_bytes());
    }
    let hex_upper: String = ascii.iter().map(|b| format!("{b:02X}")).collect();
    let hex_lower: String = ascii.iter().map(|b| format!("{b:02x}")).collect();
    let has_bytes = |hay: &[u8]| {
        hay.windows(ascii.len()).any(|w| w == ascii)
            || hay.windows(utf16be.len()).any(|w| w == utf16be.as_slice())
            || hay.windows(hex_upper.len()).any(|w| w == hex_upper.as_bytes())
            || hay.windows(hex_lower.len()).any(|w| w == hex_lower.as_bytes())
    };
    if has_bytes(pdf_bytes) {
        return true;
    }
    if let Ok(doc) = lopdf::Document::load_mem(pdf_bytes) {
        fn obj_has(obj: &lopdf::Object, check: &dyn Fn(&[u8]) -> bool) -> bool {
            match obj {
                lopdf::Object::String(b, _) | lopdf::Object::Name(b) => check(b),
                lopdf::Object::Array(arr) => arr.iter().any(|o| obj_has(o, check)),
                lopdf::Object::Dictionary(d) => d.iter().any(|(_, v)| obj_has(v, check)),
                lopdf::Object::Stream(s) => {
                    if s.dict.iter().any(|(_, v)| obj_has(v, check)) || check(&s.content) {
                        return true;
                    }
                    if let Ok(raw) = s.decompressed_content() {
                        if check(&raw) {
                            return true;
                        }
                        if let Ok(content) = lopdf::content::Content::decode(&raw) {
                            for op in &content.operations {
                                if op.operands.iter().any(|o| obj_has(o, check)) {
                                    return true;
                                }
                            }
                        }
                    }
                    false
                }
                _ => false,
            }
        }
        for obj in doc.objects.values() {
            if obj_has(obj, &has_bytes) {
                return true;
            }
        }
    }
    false
}

#[test]
fn test_l3_3_redaction_strips_thumb_and_actualtext_alt() {
    use lopdf::{Dictionary, Document, Object, Stream, StringFormat};

    // 1. Page /Thumb: redacting page 0 must remove page 0's /Thumb and purge its stream,
    //    while keeping page 1's /Thumb intact!
    {
        let plain_2p = build_multi_page_plain_pdf(2);
        let mut doc = Document::load_mem(&plain_2p).unwrap();
        let pages = doc.get_pages();
        let p0 = *pages.get(&1).unwrap();
        let p1 = *pages.get(&2).unwrap();

        // Unique markers inside the thumbnail image streams so we can prove p0's thumb stream is
        // completely purged (not even orphaned) while p1's thumb survives.
        let make_thumb = |doc: &mut Document, tag: &[u8]| -> lopdf::ObjectId {
            let mut d = Dictionary::new();
            d.set("Type", "XObject");
            d.set("Subtype", "Image");
            d.set("Width", 8i64);
            d.set("Height", 8i64);
            d.set("ColorSpace", "DeviceGray");
            d.set("BitsPerComponent", 8i64);
            let mut pixels = vec![128u8; 64];
            pixels[..tag.len()].copy_from_slice(tag);
            doc.add_object(Object::Stream(Stream::new(d, pixels)))
        };
        let t0_id = make_thumb(&mut doc, b"THUMB_SECRET_P0!");
        let t1_id = make_thumb(&mut doc, b"THUMB_SAFE_P1!!!");
        doc.get_dictionary_mut(p0).unwrap().set("Thumb", Object::Reference(t0_id));
        doc.get_dictionary_mut(p1).unwrap().set("Thumb", Object::Reference(t1_id));
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        assert!(pdf_contains_secret_string(&bytes, "THUMB_SECRET_P0!"));
        assert!(pdf_contains_secret_string(&bytes, "THUMB_SAFE_P1!!!"));

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("thumbs.pdf", bytes).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect { x: 0.08, y: 0.12, w: 0.40, h: 0.10 }],
            [0, 0, 0, 255],
        )
        .unwrap();
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let out_doc = Document::load_mem(&out).unwrap();
        let out_pages = out_doc.get_pages();
        let out_p0 = out_doc.get_dictionary(*out_pages.get(&1).unwrap()).unwrap();
        let out_p1 = out_doc.get_dictionary(*out_pages.get(&2).unwrap()).unwrap();
        assert!(
            out_p0.get(b"Thumb").is_err(),
            "page 0 /Thumb must be removed after redaction!"
        );
        assert!(
            !pdf_contains_secret_string(&out, "THUMB_SECRET_P0!"),
            "page 0 /Thumb image stream bytes still survived in saved PDF!"
        );
        assert!(
            out_p1.get(b"Thumb").is_ok() && pdf_contains_secret_string(&out, "THUMB_SAFE_P1!!!"),
            "untouched page 1 /Thumb was unexpectedly lost!"
        );
    }

    // 2. Inline /ActualText + /Alt (direct BDC dict & indirect /Resources /Properties) AND
    //    Tagged PDF /StructTreeRoot /StructElem (/ActualText + /Alt on removed text, scrubbed
    //    image, shared MCID, and untouched safe element).
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();

        let mut font_d = Dictionary::new();
        font_d.set("Type", "Font");
        font_d.set("Subtype", "Type1");
        font_d.set("BaseFont", "Helvetica");
        let font_id = doc.add_object(font_d);

        // 20x20 red RGB image (placed at y=400..460, x=72..132)
        let mut img_d = Dictionary::new();
        img_d.set("Type", "XObject");
        img_d.set("Subtype", "Image");
        img_d.set("Width", 20i64);
        img_d.set("Height", 20i64);
        img_d.set("ColorSpace", "DeviceRGB");
        img_d.set("BitsPerComponent", 8i64);
        let mut img_rgb = Vec::with_capacity(20 * 20 * 3);
        for _ in 0..(20 * 20) {
            img_rgb.extend_from_slice(&[220, 20, 20]);
        }
        let img_id = doc.add_object(Object::Stream(Stream::new(img_d, img_rgb)));

        // Indirect /Properties entry /MCProp0 with /ActualText and /Alt
        let mut prop_secret = Dictionary::new();
        prop_secret.set(
            "ActualText",
            Object::String(b"SECRET_PROP_ACTUAL".to_vec(), StringFormat::Literal),
        );
        prop_secret.set(
            "Alt",
            Object::String(b"SECRET_PROP_ALT".to_vec(), StringFormat::Literal),
        );
        let prop_secret_id = doc.add_object(prop_secret);

        let mut props = Dictionary::new();
        props.set("MCProp0", Object::Reference(prop_secret_id));
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(font_id));
        let mut xobjs = Dictionary::new();
        xobjs.set("Im0", Object::Reference(img_id));
        let mut resources = Dictionary::new();
        resources.set("Font", Object::Dictionary(fonts));
        resources.set("XObject", Object::Dictionary(xobjs));
        resources.set("Properties", Object::Dictionary(props));

        // Page 600x800 (UI top y=0 maps to PDF y=800):
        // - PDF y=700 (UI norm y=0.125): inline BDC ActualText/Alt around redacted text
        // - PDF y=650 (UI norm y=0.1875): indirect /MCProp0 around redacted text
        // - PDF y=600 (UI norm y=0.25): /P <</MCID 0>> BDC around redacted text
        // - PDF y=400..460 (UI norm y=0.425..0.50): /Figure <</MCID 1>> BDC around scrubbed image
        // - PDF y=550 (redacted) & y=250 (safe) BOTH inside /P <</MCID 2>> (shared MCID!)
        // - PDF y=150 (UI norm y=0.8125): safe inline BDC + /P <</MCID 3>> safe text
        let content_str = concat!(
            "/Span <</ActualText (SECRET_INLINE_ACTUAL) /Alt (SECRET_INLINE_ALT)>> BDC\n",
            "BT /F1 14 Tf 72 700 Td (SECRET_VIS_1) Tj ET\n",
            "EMC\n",
            "/Span /MCProp0 BDC\n",
            "BT /F1 14 Tf 72 650 Td (SECRET_VIS_2) Tj ET\n",
            "EMC\n",
            "/P <</MCID 0>> BDC\n",
            "BT /F1 14 Tf 72 600 Td (SECRET_STRUCT_VIS) Tj ET\n",
            "EMC\n",
            "/Figure <</MCID 1>> BDC\n",
            "q 60 0 0 60 72 400 cm /Im0 Do Q\n",
            "EMC\n",
            "/P <</MCID 2>> BDC\n",
            "BT /F1 14 Tf 72 550 Td (SECRET_SHARED_PART) Tj ET\n",
            "BT /F1 14 Tf 72 250 Td (SAFE_SHARED_PART) Tj ET\n",
            "EMC\n",
            "/Span <</ActualText (SAFE_INLINE_ACTUAL) /Alt (SAFE_INLINE_ALT)>> BDC\n",
            "BT /F1 14 Tf 72 180 Td (SAFE_VIS_1) Tj ET\n",
            "EMC\n",
            "/P <</MCID 3>> BDC\n",
            "BT /F1 14 Tf 72 120 Td (SAFE_STRUCT_VIS) Tj ET\n",
            "EMC\n",
        );
        let content_id = doc.add_object(Object::Stream(Stream::new(
            Dictionary::new(),
            content_str.as_bytes().to_vec(),
        )));

        let mut page_d = Dictionary::new();
        page_d.set("Type", "Page");
        page_d.set("Parent", Object::Reference(pages_id));
        page_d.set("MediaBox", vec![0.into(), 0.into(), 600.into(), 800.into()]);
        page_d.set("Resources", Object::Dictionary(resources));
        page_d.set("Contents", Object::Reference(content_id));
        let page_id = doc.add_object(page_d);

        let mut pages_d = Dictionary::new();
        pages_d.set("Type", "Pages");
        pages_d.set("Kids", vec![Object::Reference(page_id)]);
        pages_d.set("Count", 1i64);
        doc.objects.insert(pages_id, Object::Dictionary(pages_d));

        // Build /StructTreeRoot with StructElem entries for MCID 0, 1, 2, 3
        let struct_root_id = doc.new_object_id();
        let make_elem = |doc: &mut Document, mcid: i64, actual: &str, alt: &str| {
            let mut d = Dictionary::new();
            d.set("Type", "StructElem");
            d.set("S", "P");
            d.set("P", Object::Reference(struct_root_id));
            d.set("Pg", Object::Reference(page_id));
            d.set("K", mcid);
            d.set(
                "ActualText",
                Object::String(actual.as_bytes().to_vec(), StringFormat::Literal),
            );
            d.set(
                "Alt",
                Object::String(alt.as_bytes().to_vec(), StringFormat::Literal),
            );
            doc.add_object(d)
        };
        let e0 = make_elem(&mut doc, 0, "SECRET_STRUCT_ACTUAL", "SECRET_STRUCT_ALT");
        let e1 = make_elem(&mut doc, 1, "SECRET_IMG_ACTUAL", "SECRET_IMG_ALT");
        let e2 = make_elem(&mut doc, 2, "SECRET_SHARED_ACTUAL", "SECRET_SHARED_ALT");
        let e3 = make_elem(&mut doc, 3, "SAFE_STRUCT_ACTUAL", "SAFE_STRUCT_ALT");

        let mut sr = Dictionary::new();
        sr.set("Type", "StructTreeRoot");
        sr.set(
            "K",
            Object::Array(vec![
                Object::Reference(e0),
                Object::Reference(e1),
                Object::Reference(e2),
                Object::Reference(e3),
            ]),
        );
        doc.objects.insert(struct_root_id, Object::Dictionary(sr));

        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", Object::Reference(pages_id));
        catalog.set("StructTreeRoot", Object::Reference(struct_root_id));
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", Object::Reference(catalog_id));

        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("tagged_secrets.pdf", bytes).unwrap();
        // Redact the upper half (UI norm y=0.05..0.55 => PDF y=360..760): covers inline BDC,
        // /MCProp0, MCID 0, image MCID 1, and secret part of MCID 2, leaving y=120..250 untouched!
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect { x: 0.08, y: 0.05, w: 0.60, h: 0.50 }],
            [0, 0, 0, 255],
        )
        .unwrap();
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();

        for secret in [
            "SECRET_INLINE_ACTUAL",
            "SECRET_INLINE_ALT",
            "SECRET_PROP_ACTUAL",
            "SECRET_PROP_ALT",
            "SECRET_STRUCT_ACTUAL",
            "SECRET_STRUCT_ALT",
            "SECRET_IMG_ACTUAL",
            "SECRET_IMG_ALT",
            "SECRET_SHARED_ACTUAL",
            "SECRET_SHARED_ALT",
            "SECRET_VIS_1",
            "SECRET_VIS_2",
            "SECRET_STRUCT_VIS",
            "SECRET_SHARED_PART",
        ] {
            assert!(
                !pdf_contains_secret_string(&out, secret),
                "LEAK: redacted string {secret:?} still survived in saved PDF!"
            );
        }

        // Untouched safe elements on the same page must remain intact!
        // Untouched safe elements on the same page must remain intact!
        for safe in [
            "SAFE_INLINE_ACTUAL",
            "SAFE_INLINE_ALT",
            "SAFE_STRUCT_ACTUAL",
            "SAFE_STRUCT_ALT",
            "SAFE_VIS_1",
            "SAFE_STRUCT_VIS",
            "SAFE_SHARED_PART",
        ] {
            assert!(
                pdf_contains_secret_string(&out, safe),
                "safe string {safe:?} on untouched area was unexpectedly stripped!"
            );
        }

        // Also verify extracted page text has zero secret text and keeps all safe visible text!
        let extracted = mgr.extract_page_text(&info.doc_id, 0).unwrap();
        for vis_secret in ["SECRET_VIS_1", "SECRET_VIS_2", "SECRET_STRUCT_VIS", "SECRET_SHARED_PART"] {
            assert!(!extracted.contains(vis_secret), "extracted text leaked {vis_secret}: {extracted:?}");
        }
        for vis_safe in ["SAFE_INLINE_ACTUAL", "SAFE_STRUCT_VIS", "SAFE_SHARED_PART"] {
            assert!(extracted.contains(vis_safe), "extracted text lost {vis_safe}: {extracted:?}");
        }
    }
}

#[cfg(windows)]
#[test]
fn test_l3_4_export_images_and_text_use_atomic_write() {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;

    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("rustpdf_l3_4_{pid}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let mgr = DocumentManager::new();
    let info = mgr.create_blank_pdf(595.28, 841.89).unwrap();
    mgr.add_text_object(
        &info.doc_id, 0, "EXPORT_ATOMIC_TEXT", 0.1, 0.2, "Arial", false, false, 14.0, [0, 0, 0, 255],
    )
    .unwrap();

    // 1. export_doc_to_text must atomically replace (open share_mode(7) handle keeps reading old bytes)
    let txt_path = root.join("exported.txt");
    let old_txt = b"OLD_TEXT_SENTINEL".to_vec();
    std::fs::write(&txt_path, &old_txt).unwrap();
    let mut old_txt_handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(7)
        .open(&txt_path)
        .unwrap();
    mgr.export_doc_to_text(&info.doc_id, &[0], txt_path.to_str().unwrap())
        .unwrap();
    old_txt_handle.seek(SeekFrom::Start(0)).unwrap();
    let mut seen_old = Vec::new();
    old_txt_handle.read_to_end(&mut seen_old).unwrap();
    drop(old_txt_handle);
    assert_eq!(
        seen_old, old_txt,
        "export_doc_to_text truncated existing file in place instead of replacing atomically!"
    );
    let new_txt = std::fs::read_to_string(&txt_path).unwrap();
    assert!(new_txt.contains("EXPORT_ATOMIC_TEXT"));

    // 2. export_pages_to_images must atomically replace existing image file
    let img_dir = root.join("imgs");
    std::fs::create_dir_all(&img_dir).unwrap();
    let first_imgs = mgr
        .export_pages_to_images(&info.doc_id, &[0], img_dir.to_str().unwrap(), "png", 72)
        .unwrap();
    assert_eq!(first_imgs.len(), 1);
    let img_path = std::path::PathBuf::from(&first_imgs[0]);
    let old_img = b"OLD_PNG_SENTINEL_BYTES".to_vec();
    std::fs::write(&img_path, &old_img).unwrap();
    let mut old_img_handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(7)
        .open(&img_path)
        .unwrap();
    mgr.export_pages_to_images(&info.doc_id, &[0], img_dir.to_str().unwrap(), "png", 72)
        .unwrap();
    old_img_handle.seek(SeekFrom::Start(0)).unwrap();
    let mut seen_old_img = Vec::new();
    old_img_handle.read_to_end(&mut seen_old_img).unwrap();
    drop(old_img_handle);
    assert_eq!(
        seen_old_img, old_img,
        "export_pages_to_images truncated existing file in place instead of replacing atomically!"
    );
    let new_img = std::fs::read(&img_path).unwrap();
    assert!(new_img.starts_with(b"\x89PNG"), "expected valid PNG output");

    // 3. Long path (> 260 chars) for export_doc_to_text
    let mut long_dir = root.clone();
    while long_dir.to_string_lossy().len() < 265 {
        long_dir = long_dir.join("export_long_seg_1234567890");
    }
    let ext_long_dir = format!(r"\\?\{}", long_dir.to_string_lossy());
    std::fs::create_dir_all(&ext_long_dir).unwrap();
    let long_txt = long_dir.join("exported_long_document_text.txt");
    mgr.export_doc_to_text(&info.doc_id, &[0], long_txt.to_str().unwrap())
        .expect("export_doc_to_text must support >260 char long path");
    let ext_long_txt = format!(r"\\?\{}", long_txt.to_string_lossy());
    assert!(std::fs::read_to_string(&ext_long_txt)
        .unwrap()
        .contains("EXPORT_ATOMIC_TEXT"));

    let ext_root = format!(r"\\?\{}", root.to_string_lossy());
    let _ = std::fs::remove_dir_all(&ext_root);
}

fn render_all_pages_and_text(
    bytes: &[u8],
    password: Option<&str>,
) -> Vec<(String, Vec<u8>)> {
    crate::pdfium_ffi::with_pdfium(|api| {
        let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes.to_vec(), password)?;
        let n = doc.page_count();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let txt = crate::render::extract_page_text(api, &doc, i)?;
            let (_w, _h, bgra) = crate::render::render_page_bgra(api, &doc, i, 1.0, 2048)?;
            out.push((txt, bgra));
        }
        Ok(out)
    })
    .unwrap_or_else(|e| panic!("PDFium render_all_pages_and_text failed (pw={password:?}): {e}"))
}

/// Build a V2 (RC4-128) encrypted PDF whose encrypted page content stream literally contains the
/// ASCII sequence `endobj` inside its ciphertext (by exploiting RC4's XOR linearity on a PDF
/// comment prefix). PDFium reads `/Length` and renders `ENDOBJ_VISIBLE_TEXT` cleanly, whereas
/// `lopdf`'s `extract_raw_object` truncates the stream at `endobj` and silently drops the page!
fn build_rc4_stream_with_endobj_pdf(user_pw: &str, owner_pw: &str) -> Vec<u8> {
    use lopdf::{dictionary, Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream, StringFormat};

    let build_with_prefix = |comment_pad: &[u8]| -> (Vec<u8>, lopdf::ObjectId) {
        let mut doc = Document::with_version("1.4");
        doc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let res_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        });
        let mut content_bytes = Vec::new();
        content_bytes.extend_from_slice(b"% ");
        content_bytes.extend_from_slice(comment_pad);
        content_bytes.extend_from_slice(b"\nBT /F1 18 Tf 72 720 Td (ENDOBJ_VISIBLE_TEXT) Tj ET\n");
        let content_id = doc.add_object(Stream::new(Dictionary::new(), content_bytes));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id,
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        let info_id = doc.add_object(dictionary! {
            "Title" => Object::String(b"OriginalTitle".to_vec(), StringFormat::Literal),
        });
        doc.trailer.set(b"Root", catalog_id);
        doc.trailer.set(b"Info", info_id);
        let id_b = vec![0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC, 0xED, 0xFE, 0x0F];
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(id_b.clone(), StringFormat::Hexadecimal),
                Object::String(id_b, StringFormat::Hexadecimal),
            ]),
        );

        let state = EncryptionState::try_from(EncryptionVersion::V2 {
            document: &doc,
            owner_password: owner_pw,
            user_password: user_pw,
            key_length: 128,
            permissions: Permissions::PRINTABLE | Permissions::COPYABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        (out, content_id)
    };

    // First pass: probe the RC4 keystream on the comment line so we can choose a comment slice
    // (free of \r and \n) whose RC4 ciphertext is literally b"endobj"!
    let mut pad = vec![b'A'; 48];
    let (probe_bytes, content_id) = build_with_prefix(&pad);
    // Find the raw encrypted stream content of `content_id` in `probe_bytes`
    let hdr = format!("{} 0 obj", content_id.0);
    let obj_pos = probe_bytes.windows(hdr.len()).position(|w| w == hdr.as_bytes()).unwrap();
    let stm_rel = probe_bytes[obj_pos..].windows(7).position(|w| w == b"stream\n").unwrap();
    let stm_start = obj_pos + stm_rel + 7;
    let mut patched_ok = false;
    for offset in 0..40 {
        let mut cand = [0u8; 6];
        let mut clean = true;
        for i in 0..6 {
            let ks = probe_bytes[stm_start + 2 + offset + i] ^ b'A';
            let pt = ks ^ b"endobj"[i];
            if pt == b'\n' || pt == b'\r' {
                clean = false;
                break;
            }
            cand[i] = pt;
        }
        if clean {
            pad[offset..offset + 6].copy_from_slice(&cand);
            patched_ok = true;
            break;
        }
    }
    assert!(patched_ok, "failed to find newline-free RC4 offset for endobj");
    let (final_bytes, _) = build_with_prefix(&pad);
    // Confirm the stream payload itself contains literal b"endobj" before `endstream`
    let stm_end = final_bytes[stm_start..].windows(9).position(|w| w == b"endstream").unwrap();
    assert!(
        final_bytes[stm_start..stm_start + stm_end].windows(6).any(|w| w == b"endobj"),
        "encrypted content stream must contain literal 'endobj' bytes"
    );
    final_bytes
}

/// Build a V4 encrypted PDF with either `/EFF /StdCF` set or `/StmF` & `/StrF` omitted (defaulting
/// to `/Identity` per ISO 32000-1 Table 20).
fn build_v4_eff_or_absent_stmf_pdf(
    user_pw: &str,
    owner_pw: &str,
    omit_stmf: bool,
    with_eff: bool,
) -> Vec<u8> {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
    use lopdf::{dictionary, Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream, StringFormat};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    let mut doc = Document::with_version("1.6");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let res_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content_bytes = b"BT /F1 18 Tf 72 720 Td (V4_SPECIAL_TEXT) Tj ET\n".to_vec();
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content_bytes));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => res_id,
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    let info_id = doc.add_object(dictionary! {
        "Title" => Object::String(b"OriginalTitle".to_vec(), StringFormat::Literal),
    });
    doc.trailer.set(b"Root", catalog_id);
    doc.trailer.set(b"Info", info_id);
    let id_b = vec![0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC, 0xED, 0xFE, 0x0F];
    doc.trailer.set(
        b"ID",
        Object::Array(vec![
            Object::String(id_b.clone(), StringFormat::Hexadecimal),
            Object::String(id_b, StringFormat::Hexadecimal),
        ]),
    );

    let cf: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let filter_name = if omit_stmf { b"Identity".to_vec() } else { b"StdCF".to_vec() };
    let state = EncryptionState::try_from(EncryptionVersion::V4 {
        document: &doc,
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
        stream_filter: filter_name.clone(),
        string_filter: filter_name,
        owner_password: owner_pw,
        user_password: user_pw,
        permissions: Permissions::PRINTABLE | Permissions::COPYABLE,
    })
    .unwrap();
    doc.encrypt(&state).unwrap();

    if omit_stmf || with_eff {
        let enc_ref = doc.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        let enc_dict = doc.get_dictionary_mut(enc_ref).unwrap();
        if omit_stmf {
            enc_dict.remove(b"StmF");
            enc_dict.remove(b"StrF");
        }
        if with_eff {
            // Set `/EFF /Identity` (distinct from `/StmF /StdCF`) so lopdf cannot preserve it.
            // (Per Lượt 5 A9(3), `/EFF` matching `/StmF` is handled normally.)
            enc_dict.set(b"EFF", Object::Name(b"Identity".to_vec()));
        }
    }

    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Build a V4 encrypted linearized-style PDF (two xref sections: first-page xref near start with
/// `/Prev <main_xref>` and main xref near end) with `/IDTree` before `/ID` and an indirect `/ID`.
fn build_linearized_indirect_id_with_idtree_pdf(user_pw: &str, owner_pw: &str) -> Vec<u8> {
    let plain = build_plain_text_and_image_pdf();
    let enc = {
        use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
        use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions, StringFormat};
        use std::collections::BTreeMap;
        use std::sync::Arc;
        let mut doc = Document::load_mem(&plain).unwrap();
        doc.version = "1.6".to_string();
        let id_b = vec![0xAA, 0xBB, 0xCC, 0xDD, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0x00, 0xAB, 0xCD];
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(id_b.clone(), StringFormat::Hexadecimal),
                Object::String(id_b, StringFormat::Hexadecimal),
            ]),
        );
        let cf: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
        let state = EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner_pw,
            user_password: user_pw,
            permissions: Permissions::PRINTABLE | Permissions::COPYABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    // Convert into a linearized-layout PDF:
    //   %PDF-1.6
    //   <id_obj> (indirect /ID)
    //   <first-page xref near start with /Prev <main_xref_offset> and /IDTree ... /ID <id_ref>>
    //   <rest of original objects + main xref near end>
    //   startxref <first_xref_offset> %%EOF
    // Standard PDF readers (PDFium & lopdf) read startxref -> first-page xref -> follow /Prev -> main xref!
    let base_ind = make_indirect_file_id_pdf(&enc);
    // Extract main xref offset from base_ind
    let sx_pos = base_ind.windows(9).rposition(|w| w == b"startxref").unwrap();
    let main_xref_offset: usize = std::str::from_utf8(&base_ind[sx_pos + 9..])
        .unwrap()
        .lines()
        .find_map(|l| l.trim().parse::<usize>().ok())
        .unwrap();
    let trailer_pos = base_ind[main_xref_offset..]
        .windows(7)
        .position(|w| w == b"trailer")
        .unwrap()
        + main_xref_offset;
    let trailer_str = String::from_utf8_lossy(&base_ind[trailer_pos..sx_pos]).to_string();
    // Extract Size, Root, Encrypt, ID ref from main trailer
    let probe = lopdf::Document::load_mem(&base_ind).unwrap();
    let size = probe.reference_table.size;
    let root_ref = probe.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let enc_ref = probe.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
    let id_ref = probe.trailer.get(b"ID").unwrap().as_reference().unwrap();

    // Build front dummy xref with /Prev pointing to the shifted main xref!
    // To keep exact byte offsets easy, place the first-page xref BEFORE main objects at fixed padded width,
    // OR simpler: put base_ind objects intact (no shift!) and just prepend NOTHING; instead place first-page
    // xref in an object-free gap? Wait: in real linearized PDFs, first-page xref is BEFORE the second half of objects.
    // Let's construct a genuine two-section linearized file by re-emitting objects into two halves!
    let mut all_objs: Vec<(u32, u16, Vec<u8>)> = Vec::new();
    let mut sorted_entries: Vec<(u32, usize, u16)> = probe
        .reference_table
        .entries
        .iter()
        .filter_map(|(&n, e)| match *e {
            lopdf::xref::XrefEntry::Normal { offset, generation } => Some((n, offset as usize, generation)),
            _ => None,
        })
        .collect();
    sorted_entries.sort_by_key(|&(_, off, _)| off);
    for (i, &(n, off, gen)) in sorted_entries.iter().enumerate() {
        let end = sorted_entries
            .get(i + 1)
            .map(|&(_, next_off, _)| next_off)
            .unwrap_or(main_xref_offset);
        all_objs.push((n, gen, base_ind[off..end].to_vec()));
    }

    let mid = (all_objs.len() / 2).max(1);
    let mut lin_obj_id = size;
    let idtree_obj_id = size + 1;
    let new_size = size + 2;

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.6\n%\xE2\xE3\xCF\xD3\n");
    let lin_off = out.len();
    out.extend_from_slice(
        format!("{lin_obj_id} 0 obj\n<< /Linearized 1 /L 0 /H [0 0] /O {} /E 0 /N 1 /T 0 >>\nendobj\n", root_ref.0).as_bytes(),
    );
    let idtree_off = out.len();
    out.extend_from_slice(format!("{idtree_obj_id} 0 obj\n<< /Names [] >>\nendobj\n").as_bytes());

    let mut first_half_offs: Vec<(u32, u16, usize)> = vec![(lin_obj_id, 0, lin_off), (idtree_obj_id, 0, idtree_off)];
    for (n, gen, raw) in &all_objs[..mid] {
        let off = out.len();
        out.extend_from_slice(raw);
        first_half_offs.push((*n, *gen, off));
    }

    // Reserve space for first-page xref + trailer (with /Prev placeholder padded to 10 digits)
    let first_xref_off = out.len();
    let mut first_xref = Vec::new();
    first_xref.extend_from_slice(b"xref\n");
    first_half_offs.sort_by_key(|&(n, _, _)| n);
    for &(n, gen, off) in &first_half_offs {
        first_xref.extend_from_slice(format!("{n} 1\n{off:010} {gen:05} n \n").as_bytes());
    }
    first_xref.extend_from_slice(
        format!(
            "trailer\n<< /Size {new_size} /Root {} {} R /Encrypt {} {} R /IDTree {idtree_obj_id} 0 R /ID {} {} R /Prev ",
            root_ref.0, root_ref.1, enc_ref.0, enc_ref.1, id_ref.0, id_ref.1
        )
        .as_bytes(),
    );
    let prev_placeholder_off = out.len() + first_xref.len();
    first_xref.extend_from_slice(b"0000000000 >>\nstartxref\n0\n%%EOF\n");
    out.extend_from_slice(&first_xref);

    // Emit second half of objects AFTER first-page xref (so shifting first-page xref would break these offsets!)
    let mut second_half_offs: Vec<(u32, u16, usize)> = Vec::new();
    for (n, gen, raw) in &all_objs[mid..] {
        let off = out.len();
        out.extend_from_slice(raw);
        second_half_offs.push((*n, *gen, off));
    }

    let second_xref_off = out.len();
    // Patch /Prev in first-page trailer with exact 10-digit offset
    let prev_str = format!("{second_xref_off:010}");
    out[prev_placeholder_off..prev_placeholder_off + 10].copy_from_slice(prev_str.as_bytes());

    out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    second_half_offs.sort_by_key(|&(n, _, _)| n);
    for &(n, gen, off) in &second_half_offs {
        out.extend_from_slice(format!("{n} 1\n{off:010} {gen:05} n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {new_size} /Root {} {} R /Encrypt {} {} R /IDTree {idtree_obj_id} 0 R /ID {} {} R >>\nstartxref\n{first_xref_off}\n%%EOF\n",
            root_ref.0, root_ref.1, enc_ref.0, enc_ref.1, id_ref.0, id_ref.1
        )
        .as_bytes(),
    );
    let _ = (trailer_str, &mut lin_obj_id);
    out
}

#[test]
fn test_l4_a_endobj_in_stream_and_v5_indirect_16b_id() {
    let pid = std::process::id();

    // 1. Point 13: stream containing literal `endobj` in encrypted PDF must survive both in-place and lopdf-based ops
    let endobj_pdf = build_rc4_stream_with_endobj_pdf("EndObjUser", "EndObjOwner");
    assert!(
        endobj_pdf.windows(6).any(|w| w == b"endobj"),
        "fixture must contain literal endobj"
    );
    let before = render_all_pages_and_text(&endobj_pdf, Some("EndObjUser"));
    assert!(
        before[0].0.contains("ENDOBJ_VISIBLE_TEXT"),
        "fixture text must render before edit: {:?}",
        before[0].0
    );

    let p1 = std::env::temp_dir().join(format!("rustpdf_l4_a_endobj_{pid}.pdf"));
    std::fs::write(&p1, &endobj_pdf).unwrap();
    let mgr = DocumentManager::new();
    let info = mgr
        .open_pdf(p1.to_str().unwrap(), Some("EndObjUser".into()))
        .unwrap();
    // In-place edit (PDFium path)
    mgr.rotate_pages(&info.doc_id, &[0], 4).unwrap();
    let after_inplace = mgr.get_raw_bytes(&info.doc_id).unwrap();
    let snap_inplace = render_all_pages_and_text(&after_inplace, Some("EndObjUser"));
    assert_eq!(snap_inplace[0].0, before[0].0, "in-place edit lost text on endobj stream PDF");
    assert_eq!(snap_inplace[0].1, before[0].1, "in-place edit changed pixels on endobj stream PDF");

    // lopdf-based edit (metadata update: must decrypt via PDFium, NOT lopdf!)
    mgr.set_doc_metadata(
        &info.doc_id,
        &crate::PdfMetadataUpdate {
            title: "UpdatedEndObj".into(),
            author: "Tester".into(),
            subject: "".into(),
            keywords: "".into(),
        },
    )
    .expect("set_doc_metadata on endobj-stream encrypted PDF failed");
    let after_meta = mgr.get_raw_bytes(&info.doc_id).unwrap();
    let snap_meta = render_all_pages_and_text(&after_meta, Some("EndObjUser"));
    assert_eq!(snap_meta[0].0, before[0].0, "set_doc_metadata lost text on endobj-stream encrypted PDF!");
    assert_eq!(snap_meta[0].1, before[0].1, "set_doc_metadata lost pixels on endobj-stream encrypted PDF!");
    let _ = std::fs::remove_file(&p1);

    // 2. Point 14: V5/AES-256 with indirect 16-byte /ID (both user-pw and owner-only) must preserve exact 16-byte /ID!
    let plain = build_plain_text_and_image_pdf();
    let expected_id: Vec<u8> = vec![
        0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF,
        0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10,
    ];
    for (tag, user_pw, owner_pw) in [
        ("v5_user_16b_id", "UserV5Id", "OwnerV5Id"),
        ("v5_owner_only_16b_id", "", "OwnerOnlyV5Id"),
    ] {
        use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
        use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions, StringFormat};
        use std::collections::BTreeMap;
        use std::sync::Arc;

        let mut doc = Document::load_mem(&plain).unwrap();
        doc.version = "2.0".to_string();
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(expected_id.clone(), StringFormat::Hexadecimal),
                Object::String(expected_id.clone(), StringFormat::Hexadecimal),
            ]),
        );
        let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        let fk = [0x42u8; 32];
        let state = EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
            file_encryption_key: &fk,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner_pw,
            user_password: user_pw,
            permissions: Permissions::PRINTABLE | Permissions::COPYABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut enc_direct = Vec::new();
        doc.save_to(&mut enc_direct).unwrap();
        let enc_indirect = make_indirect_file_id_pdf(&enc_direct);

        let p = std::env::temp_dir().join(format!("rustpdf_l4_a_{tag}_{pid}.pdf"));
        std::fs::write(&p, &enc_indirect).unwrap();
        let open_pw = if user_pw.is_empty() { None } else { Some(user_pw.to_string()) };
        let dinfo = mgr.open_pdf(p.to_str().unwrap(), open_pw.clone()).unwrap();
        mgr.set_doc_metadata(
            &dinfo.doc_id,
            &crate::PdfMetadataUpdate {
                title: format!("Meta_{tag}"),
                author: "".into(),
                subject: "".into(),
                keywords: "".into(),
            },
        )
        .unwrap_or_else(|e| panic!("{tag}: set_doc_metadata failed: {e}"));
        let out_bytes = mgr.get_raw_bytes(&dinfo.doc_id).unwrap();

        // Inspect /ID byte-for-byte in the saved encrypted PDF
        let out_doc = Document::load_mem_with_options(
            &out_bytes,
            lopdf::LoadOptions::with_password(user_pw),
        )
        .unwrap_or_else(|e| panic!("{tag}: reopen saved PDF with lopdf failed: {e}"));
        let id_arr = out_doc
            .trailer
            .get(b"ID")
            .expect("saved PDF must have /ID")
            .as_array()
            .expect("saved /ID must be a direct array");
        assert_eq!(id_arr.len(), 2, "{tag}: /ID must have 2 elements");
        let b0 = id_arr[0].as_str().expect("ID[0] bytes");
        let b1 = id_arr[1].as_str().expect("ID[1] bytes");
        assert_eq!(
            b0,
            expected_id.as_slice(),
            "{tag}: V5 indirect 16-byte /ID[0] was corrupted/wiped to {b0:02X?}"
        );
        assert_eq!(
            b1,
            expected_id.as_slice(),
            "{tag}: V5 indirect 16-byte /ID[1] was corrupted/wiped to {b1:02X?}"
        );
        let _ = std::fs::remove_file(&p);
    }
}

#[test]
fn test_l4_a_eff_absent_stmf_linearized_and_idtree() {
    let pid = std::process::id();
    let mgr = DocumentManager::new();

    // 1. Point 15: PDF with /EFF -> lopdf-based ops must reject and keep doc intact; PDFium in-place ops succeed & preserve encryption
    let eff_pdf = build_v4_eff_or_absent_stmf_pdf("EffUser", "EffOwner", false, true);
    let p_eff = std::env::temp_dir().join(format!("rustpdf_l4_a_eff_{pid}.pdf"));
    std::fs::write(&p_eff, &eff_pdf).unwrap();
    let info_eff = mgr
        .open_pdf(p_eff.to_str().unwrap(), Some("EffUser".into()))
        .unwrap();
    let before_eff_bytes = mgr.get_raw_bytes(&info_eff.doc_id).unwrap();
    let before_eff_render = render_all_pages_and_text(&before_eff_bytes, Some("EffUser"));
    // lopdf-based ops must reject
    assert!(
        mgr.set_doc_metadata(
            &info_eff.doc_id,
            &crate::PdfMetadataUpdate {
                title: "ShouldFail".into(),
                author: "".into(),
                subject: "".into(),
                keywords: "".into(),
            },
        )
        .is_err(),
        "set_doc_metadata must reject /EFF PDF instead of silently dropping /EFF"
    );
    assert!(
        mgr.extract_pages_to_doc(&info_eff.doc_id, &[0]).is_err(),
        "extract_pages_to_doc must reject /EFF PDF"
    );
    assert_eq!(
        mgr.get_raw_bytes(&info_eff.doc_id).unwrap(),
        before_eff_bytes,
        "document bytes must remain unchanged after rejected /EFF op"
    );
    // In-place PDFium edit must succeed and preserve encryption & content
    mgr.add_page_annotation(
        &info_eff.doc_id,
        0,
        &crate::CreateAnnotationReq::Note {
            x: 0.3,
            y: 0.3,
            contents: "EFF in-place note".into(),
            color_rgba: [255, 220, 0, 255],
        },
    )
    .expect("PDFium in-place edit must succeed on /EFF PDF");
    let after_eff = mgr.get_raw_bytes(&info_eff.doc_id).unwrap();
    crate::pdfium_ffi::with_pdfium(|api| {
        assert!(crate::pdfium_ffi::OwnedDoc::from_bytes(api, after_eff.clone(), None).is_err());
        let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, after_eff.clone(), Some("EffUser"))?;
        assert_eq!(d.page_count(), 1);
        Ok(())
    })
    .unwrap();
    let after_eff_render = render_all_pages_and_text(&after_eff, Some("EffUser"));
    assert_eq!(after_eff_render[0].0, before_eff_render[0].0);
    let _ = std::fs::remove_file(&p_eff);

    // 2. Point 16: V4/V5 PDF omitting /StmF (or /StrF) -> extract_protection + reapply_protection
    // must normalize omitted entries to `/Identity`, NEVER empty name `/`.
    let no_stmf_pdf = build_v4_eff_or_absent_stmf_pdf("NoStmUser", "NoStmOwner", true, false);
    {
        // Direct protection roundtrip on V4 with omitted /StmF & /StrF
        let prot = crate::security::extract_protection(&no_stmf_pdf, Some("NoStmUser"))
            .expect("extract_protection on absent-/StmF V4 PDF must succeed")
            .expect("must detect encryption on absent-/StmF V4 PDF");
        let plain_inner = build_plain_text_and_image_pdf();
        let re_enc = crate::security::reapply_protection(&plain_inner, &prot)
            .expect("reapply_protection on absent-/StmF V4 PDF must succeed");
        let probe_nostm = lopdf::Document::load_mem(&re_enc).unwrap();
        let enc_dict = probe_nostm.get_encrypted().expect("must remain encrypted");
        for key in [b"StmF".as_slice(), b"StrF".as_slice()] {
            let fname = enc_dict
                .get(key)
                .and_then(|o| o.as_name())
                .expect("saved /Encrypt must have explicit filter name");
            assert_eq!(
                fname,
                b"Identity",
                "omitted /{} must serialize as /Identity, got {:?}",
                String::from_utf8_lossy(key),
                String::from_utf8_lossy(fname)
            );
        }
        // Also verify lopdf reopens cleanly with both user and owner passwords
        assert!(lopdf::Document::load_mem_with_options(
            &re_enc,
            lopdf::LoadOptions::with_password("NoStmUser")
        )
        .is_ok());
        assert!(lopdf::Document::load_mem_with_options(
            &re_enc,
            lopdf::LoadOptions::with_password("NoStmOwner")
        )
        .is_ok());
    }
    // Also test a PDFium-openable V4 PDF that omits only `/StrF` (or `/StmF`) if PDFium accepts it,
    // plus full end-to-end set_doc_metadata on a V5 PDF with omitted `/StmF` & `/StrF`:
    {
        use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
        use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions, StringFormat};
        use std::collections::BTreeMap;
        use std::sync::Arc;
        let plain_v5 = build_plain_text_and_image_pdf();
        let mut doc = Document::load_mem(&plain_v5).unwrap();
        doc.version = "2.0".to_string();
        let id_b = vec![0x22u8; 16];
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(id_b.clone(), StringFormat::Hexadecimal),
                Object::String(id_b, StringFormat::Hexadecimal),
            ]),
        );
        let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        let fk = [0x77u8; 32];
        let state = EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
            file_encryption_key: &fk,
            stream_filter: b"Identity".to_vec(),
            string_filter: b"Identity".to_vec(),
            owner_password: "V5NoStmOwner",
            user_password: "V5NoStmUser",
            permissions: Permissions::PRINTABLE | Permissions::COPYABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let enc_ref = doc.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        let enc_d = doc.get_dictionary_mut(enc_ref).unwrap();
        enc_d.remove(b"StmF");
        enc_d.remove(b"StrF");
        let mut v5_nostm = Vec::new();
        doc.save_to(&mut v5_nostm).unwrap();

        let prot5 = crate::security::extract_protection(&v5_nostm, Some("V5NoStmUser"))
            .expect("extract_protection on V5 absent-/StmF must succeed")
            .expect("V5 absent-/StmF must be detected as encrypted");
        let re5 = crate::security::reapply_protection(&plain_v5, &prot5).unwrap();
        let probe5 = lopdf::Document::load_mem(&re5).unwrap();
        let enc5 = probe5.get_encrypted().unwrap();
        assert_eq!(enc5.get(b"StmF").unwrap().as_name().unwrap(), b"Identity");
        assert_eq!(enc5.get(b"StrF").unwrap().as_name().unwrap(), b"Identity");
        // If PDFium opens V5 absent-StmF, also run full manager flow
        if crate::pdfium_ffi::with_pdfium(|api| {
            crate::pdfium_ffi::OwnedDoc::from_bytes(api, v5_nostm.clone(), Some("V5NoStmUser"))
                .map(|_| ())
        })
        .is_ok()
        {
            let before_v5 = render_all_pages_and_text(&v5_nostm, Some("V5NoStmUser"));
            let p_nostm = std::env::temp_dir().join(format!("rustpdf_l4_a_nostmf_{pid}.pdf"));
            std::fs::write(&p_nostm, &v5_nostm).unwrap();
            let info_nostm = mgr
                .open_pdf(p_nostm.to_str().unwrap(), Some("V5NoStmUser".into()))
                .unwrap();
            mgr.set_doc_metadata(
                &info_nostm.doc_id,
                &crate::PdfMetadataUpdate {
                    title: "NoStmTitle".into(),
                    author: "".into(),
                    subject: "".into(),
                    keywords: "".into(),
                },
            )
            .expect("set_doc_metadata on V5 absent-/StmF failed");
            let saved_nostm = mgr.get_raw_bytes(&info_nostm.doc_id).unwrap();
            let after_nostm = render_all_pages_and_text(&saved_nostm, Some("V5NoStmUser"));
            assert_eq!(after_nostm[0].0, before_v5[0].0);
            assert_eq!(after_nostm[0].1, before_v5[0].1);
            let _ = std::fs::remove_file(&p_nostm);
        }
    }

    // 3. Point 17: Linearized V4 PDF with /IDTree before /ID and indirect /ID
    let lin_pdf = build_linearized_indirect_id_with_idtree_pdf("LinUser", "LinOwner");
    let before_lin = render_all_pages_and_text(&lin_pdf, Some("LinUser"));
    let p_lin = std::env::temp_dir().join(format!("rustpdf_l4_a_lin_{pid}.pdf"));
    std::fs::write(&p_lin, &lin_pdf).unwrap();
    let info_lin = mgr
        .open_pdf(p_lin.to_str().unwrap(), Some("LinUser".into()))
        .unwrap();
    mgr.set_doc_metadata(
        &info_lin.doc_id,
        &crate::PdfMetadataUpdate {
            title: "LinMeta".into(),
            author: "".into(),
            subject: "".into(),
            keywords: "".into(),
        },
    )
    .expect("set_doc_metadata on linearized indirect-/ID + /IDTree PDF failed");
    let saved_lin = mgr.get_raw_bytes(&info_lin.doc_id).unwrap();
    let after_lin = render_all_pages_and_text(&saved_lin, Some("LinUser"));
    assert_eq!(after_lin[0].0, before_lin[0].0);
    assert_eq!(after_lin[0].1, before_lin[0].1);
    crate::pdfium_ffi::with_pdfium(|api| {
        assert!(crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved_lin.clone(), None).is_err());
        let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, saved_lin.clone(), Some("LinUser"))?;
        assert_eq!(d.page_count(), 1);
        Ok(())
    })
    .unwrap();
    let _ = std::fs::remove_file(&p_lin);
}

#[test]
fn test_l4_a_version_1_6_nul_password_variant_verify_and_no_false_encrypt() {
    let pid = std::process::id();
    let mgr = DocumentManager::new();

    // 1. Point 19: encrypt_pdf_bytes V4/AES-128 on PDF 1.4 must bump version to >= 1.6
    use lopdf::dictionary;
    let mut doc14 = lopdf::Document::with_version("1.4");
    doc14.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    let pages_id = doc14.new_object_id();
    let page_id = doc14.add_object(lopdf::dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    });
    doc14.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let root_id = doc14.add_object(lopdf::dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc14.trailer.set(b"Root", root_id);
    let mut pdf14 = Vec::new();
    doc14.save_to(&mut pdf14).unwrap();
    let pdf14_hdr = String::from_utf8_lossy(&pdf14[..8]).to_string();
    assert!(pdf14_hdr == "%PDF-1.4", "expected %PDF-1.4 fixture, got {pdf14_hdr}");

    let enc14 = crate::security::encrypt_pdf_bytes(&pdf14, "AsciiPw123", "AsciiPw123").unwrap();
    let header_line = std::str::from_utf8(&enc14[..8]).unwrap();
    assert!(
        header_line >= "%PDF-1.6",
        "V4/AES-128 encrypted PDF must have version >= 1.6, got {header_line}"
    );

    // 2. Point 23: password with NUL byte must NOT silently turn into "" and open an owner-only PDF
    let owner_only = encrypt_for_test(&build_plain_text_and_image_pdf(), ProtKind::OwnerLockedOnly);
    let nul_open = crate::pdfium_ffi::with_pdfium(|api| {
        crate::pdfium_ffi::OwnedDoc::from_bytes(api, owner_only.clone(), Some("wrong\0pw"))
            .map(|_| ())
    });
    assert!(
        nul_open.is_err(),
        "password containing NUL byte must be rejected, not silently truncated to empty string!"
    );

    // save_doc_variant with NUL password must fail and NOT create output file
    let info = mgr.open_bytes("v14.pdf", pdf14.clone()).unwrap();
    let bad_out = std::env::temp_dir().join(format!("rustpdf_l4_a_bad_nul_{pid}.pdf"));
    let _ = std::fs::remove_file(&bad_out);
    assert!(
        mgr.save_doc_variant(
            &info.doc_id,
            bad_out.to_str().unwrap(),
            false,
            None,
            Some("abc\0def".into()),
        )
        .is_err(),
        "save_doc_variant must reject password containing NUL byte"
    );
    assert!(
        !bad_out.exists(),
        "save_doc_variant must not write output file when password verification fails"
    );

    // 3. Point 20: unencrypted PDF with trailing `/Encrypt` text inside damaged trailer area (lopdf fails, PDFium succeeds)
    // Build a PDF where PDFium opens it cleanly (unencrypted), yet lopdf fails and `/Encrypt` appears in last 16 KB.
    let mut plain_with_comment = build_plain_text_and_image_pdf();
    plain_with_comment.extend_from_slice(b"\n% /Encrypt fake marker in trailing comment\n");
    let p_fake = std::env::temp_dir().join(format!("rustpdf_l4_a_fake_enc_{pid}.pdf"));
    std::fs::write(&p_fake, &plain_with_comment).unwrap();
    let info_fake = mgr.open_pdf(p_fake.to_str().unwrap(), None).unwrap();
    let meta = mgr.get_doc_metadata(&info_fake.doc_id).unwrap();
    assert!(!meta.is_encrypted, "unencrypted PDF with /Encrypt comment must report is_encrypted=false");
    let _ = std::fs::remove_file(&p_fake);
}

#[test]
fn test_l4_a_matrix_content_parity_across_commands() {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
    use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions, StringFormat};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    // Build a 2-page PDF with distinct text & rectangle on each page so content parity checks all pages.
    let mgr0 = DocumentManager::new();
    let base_info = mgr0.create_blank_pdf(595.28, 841.89).unwrap();
    mgr0.organize_pages(
        &base_info.doc_id,
        &[
            crate::OrganizeStep::ExistingPage { page_index: 0, rotate_delta: 0 },
            crate::OrganizeStep::BlankPage { width_pt: 595.28, height_pt: 841.89 },
        ],
    )
    .unwrap();
    mgr0.add_text_object(&base_info.doc_id, 0, "PAGE_ONE_ALPHA_111", 0.1, 0.2, "Arial", false, false, 16.0, [0, 0, 0, 255]).unwrap();
    mgr0.insert_rect_object(&base_info.doc_id, 0, NormRect { x: 0.1, y: 0.4, w: 0.2, h: 0.1 }, [30, 90, 200, 255], [0, 0, 0, 255], 1.0).unwrap();
    mgr0.add_text_object(&base_info.doc_id, 1, "PAGE_TWO_BETA_222", 0.15, 0.25, "Arial", false, false, 16.0, [0, 0, 0, 255]).unwrap();
    mgr0.insert_rect_object(&base_info.doc_id, 1, NormRect { x: 0.5, y: 0.5, w: 0.25, h: 0.1 }, [200, 50, 40, 255], [0, 0, 0, 255], 1.0).unwrap();
    let plain2 = mgr0.get_raw_bytes(&base_info.doc_id).unwrap();

    let make_case = |user_pw: &str, owner_pw: &str, mode: &str| -> Vec<u8> {
        if mode == "objstm_v5" {
            return build_encrypted_objstm_xref_pdf(
                &plain2,
                true,
                user_pw,
                owner_pw,
                Permissions::PRINTABLE | Permissions::COPYABLE,
            );
        }
        let mut doc = Document::load_mem(&plain2).unwrap();
        let id_b = vec![0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60];
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(id_b.clone(), StringFormat::Hexadecimal),
                Object::String(id_b, StringFormat::Hexadecimal),
            ]),
        );
        let perms = Permissions::PRINTABLE | Permissions::COPYABLE;
        let state = match mode {
            "rc4_40" => EncryptionState::try_from(EncryptionVersion::V1 {
                document: &doc,
                owner_password: owner_pw,
                user_password: user_pw,
                permissions: perms,
            })
            .unwrap(),
            "rc4_128" => EncryptionState::try_from(EncryptionVersion::V2 {
                document: &doc,
                owner_password: owner_pw,
                user_password: user_pw,
                key_length: 128,
                permissions: perms,
            })
            .unwrap(),
            "aes128" => {
                doc.version = "1.6".to_string();
                let cf: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
                EncryptionState::try_from(EncryptionVersion::V4 {
                    document: &doc,
                    encrypt_metadata: false,
                    crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                    stream_filter: b"StdCF".to_vec(),
                    string_filter: b"StdCF".to_vec(),
                    owner_password: owner_pw,
                    user_password: user_pw,
                    permissions: perms,
                })
                .unwrap()
            }
            "aes256_vi" | "owner_only" => {
                doc.version = "2.0".to_string();
                let cf: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
                let fk = [0x9Au8; 32];
                EncryptionState::try_from(EncryptionVersion::V5 {
                    encrypt_metadata: true,
                    crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), cf)]),
                    file_encryption_key: &fk,
                    stream_filter: b"StdCF".to_vec(),
                    string_filter: b"StdCF".to_vec(),
                    owner_password: owner_pw,
                    user_password: user_pw,
                    permissions: perms,
                })
                .unwrap()
            }
            _ => unreachable!(),
        };
        doc.encrypt(&state).unwrap();
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    let pid = std::process::id();
    let cases = [
        ("rc4_40", Some("U40"), "O40"),
        ("rc4_128", Some("U128"), "O128"),
        ("aes128", Some("U128A"), "O128A"),
        ("aes256_vi", Some("MậtKhẩu256!"), "ChủSởHữu256!"),
        ("objstm_v5", Some("UObjStm"), "OObjStm"),
        ("owner_only", None, "OwnerOnlyL4A"),
    ];

    for (mode, user_pw, owner_pw) in cases {
        let enc_bytes = make_case(user_pw.unwrap_or(""), owner_pw, mode);
        let before = render_all_pages_and_text(&enc_bytes, user_pw);
        assert_eq!(before.len(), 2, "{mode}: expected 2 pages");
        assert!(before[0].0.contains("PAGE_ONE_ALPHA_111"));
        assert!(before[1].0.contains("PAGE_TWO_BETA_222"));

        let orig_perms = crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, enc_bytes.clone(), user_pw)?;
            assert!(d.is_encrypted(), "{mode}: fixture must report encrypted");
            Ok(d.doc_permissions())
        })
        .unwrap();

        let p = std::env::temp_dir().join(format!("rustpdf_l4_a_mat_{mode}_{pid}.pdf"));
        std::fs::write(&p, &enc_bytes).unwrap();
        let mgr = DocumentManager::new();
        let info = mgr
            .open_pdf(p.to_str().unwrap(), user_pw.map(str::to_string))
            .unwrap_or_else(|e| panic!("{mode}: open_pdf failed: {e}"));
        assert!(mgr.get_doc_metadata(&info.doc_id).unwrap().is_encrypted);

        let verify_bytes = |tag: &str, out: &[u8], check_pixels: bool| {
            crate::pdfium_ffi::with_pdfium(|api| {
                if user_pw.is_some() {
                    assert!(
                        crate::pdfium_ffi::OwnedDoc::from_bytes(api, out.to_vec(), None).is_err(),
                        "{mode}/{tag}: opened without user password!"
                    );
                }
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out.to_vec(), user_pw)?;
                assert!(d.is_encrypted(), "{mode}/{tag}: lost encryption!");
                assert_eq!(d.doc_permissions(), orig_perms, "{mode}/{tag}: permissions changed!");
                let _owner_doc = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out.to_vec(), Some(owner_pw))?;
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{mode}/{tag}: verify failed: {e}"));

            let after = render_all_pages_and_text(out, user_pw);
            assert_eq!(after.len(), before.len(), "{mode}/{tag}: page count changed");
            for i in 0..before.len() {
                assert_eq!(after[i].0, before[i].0, "{mode}/{tag}: page {i} text changed");
                if check_pixels {
                    assert_eq!(after[i].1, before[i].1, "{mode}/{tag}: page {i} rendered pixels changed");
                }
            }
        };

        // 1. In-place PDFium op (rotate 360 degrees -> exact visual parity)
        mgr.rotate_pages(&info.doc_id, &[0, 1], 4).unwrap();
        verify_bytes("rotate_inplace", &mgr.get_raw_bytes(&info.doc_id).unwrap(), true);

        // 2. lopdf-based op (set_doc_metadata -> PDFium decrypt + lopdf re-encrypt)
        mgr.set_doc_metadata(
            &info.doc_id,
            &crate::PdfMetadataUpdate {
                title: format!("Title_{mode}"),
                author: "Tester".into(),
                subject: "".into(),
                keywords: "".into(),
            },
        )
        .unwrap();
        verify_bytes("set_doc_metadata", &mgr.get_raw_bytes(&info.doc_id).unwrap(), true);

        // 3. Derived-doc op (extract_pages_to_doc)
        let ext_info = mgr.extract_pages_to_doc(&info.doc_id, &[0, 1]).unwrap();
        verify_bytes("extract_pages_to_doc", &mgr.get_raw_bytes(&ext_info.doc_id).unwrap(), true);

        // 4. replace_doc_bytes op (organize_pages keeping order)
        mgr.organize_pages(
            &info.doc_id,
            &[
                crate::OrganizeStep::ExistingPage { page_index: 0, rotate_delta: 0 },
                crate::OrganizeStep::ExistingPage { page_index: 1, rotate_delta: 0 },
            ],
        )
        .unwrap();
        verify_bytes("organize_pages", &mgr.get_raw_bytes(&info.doc_id).unwrap(), true);

        let _ = std::fs::remove_file(&p);
    }
}

#[test]
fn test_l4_b_annots_acroform_shared_value_and_struct_objr() {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream, StringFormat};

    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let res_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });

    let c1 = doc.add_object(Stream::new(
        Dictionary::new(),
        b"BT /F1 14 Tf 50 760 Td (SAFE_PAGE1_HEADER) Tj ET\n".to_vec(),
    ));
    let c2 = doc.add_object(Stream::new(
        Dictionary::new(),
        b"BT /F1 14 Tf 50 760 Td (SAFE_PAGE2_HEADER) Tj ET\n".to_vec(),
    ));

    let thumb1_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 2i64,
            "Height" => 2i64,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8i64,
        },
        vec![0xAA, 0xBB, 0xCC, 0xDD],
    )));
    let thumb2_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 2i64,
            "Height" => 2i64,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8i64,
        },
        vec![0x11, 0x22, 0x33, 0x44],
    )));

    let page1_id = doc.new_object_id();
    let page2_id = doc.new_object_id();

    // 1. Sticky note + linked Popup inside redaction area [50..250, 400..560]
    let popup_id = doc.new_object_id();
    let note_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![60.into(), 520.into(), 84.into(), 544.into()],
        "Contents" => Object::String(b"SECRET_NOTE_BODY".to_vec(), StringFormat::Literal),
        "Popup" => popup_id,
        "P" => page1_id,
    });
    doc.objects.insert(
        popup_id,
        Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Popup",
            "Rect" => vec![350.into(), 520.into(), 480.into(), 580.into()],
            "Parent" => note_id,
            "Open" => true,
            "P" => page1_id,
        }),
    );

    // 2. FreeText annot with /AP /N stream inside redaction area
    let ap_ft_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 120.into(), 30.into()],
            "Resources" => res_id,
        },
        b"BT /F1 12 Tf 4 10 Td (SECRET_FREETEXT_AP) Tj ET".to_vec(),
    )));
    let freetext_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "FreeText",
        "Rect" => vec![100.into(), 500.into(), 220.into(), 530.into()],
        "Contents" => Object::String(b"SECRET_FREETEXT_CONTENT".to_vec(), StringFormat::Literal),
        "AP" => dictionary! { "N" => ap_ft_id },
        "P" => page1_id,
    });

    // 3. Standalone AcroForm widget on page 1 inside redaction area
    let ap_solo_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 120.into(), 24.into()],
            "Resources" => res_id,
        },
        b"BT /F1 12 Tf 4 6 Td (SECRET_SOLO_AP) Tj ET".to_vec(),
    )));
    let solo_widget_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::String(b"SoloSecretField".to_vec(), StringFormat::Literal),
        "V" => Object::String(b"SECRET_SOLO_FIELD_VAL".to_vec(), StringFormat::Literal),
        "Rect" => vec![60.into(), 450.into(), 200.into(), 474.into()],
        "AP" => dictionary! { "N" => ap_solo_id },
        "P" => page1_id,
    });

    // 4. Shared AcroForm field ("SharedField") with /V on parent and 2 child widgets (Page 1 & Page 2)
    let shared_parent_id = doc.new_object_id();
    let ap_sh1_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 120.into(), 24.into()],
            "Resources" => res_id,
        },
        b"BT /F1 12 Tf 4 6 Td (SECRET_SHARED_VAL) Tj ET".to_vec(),
    )));
    let ap_sh2_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 120.into(), 24.into()],
            "Resources" => res_id,
        },
        b"BT /F1 12 Tf 4 6 Td (SECRET_SHARED_VAL) Tj ET".to_vec(),
    )));
    let w1_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Rect" => vec![60.into(), 410.into(), 200.into(), 434.into()],
        "Parent" => shared_parent_id,
        "AP" => dictionary! { "N" => ap_sh1_id },
        "P" => page1_id,
    });
    let w2_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Rect" => vec![60.into(), 410.into(), 200.into(), 434.into()],
        "Parent" => shared_parent_id,
        "AP" => dictionary! { "N" => ap_sh2_id },
        "P" => page2_id,
    });
    doc.objects.insert(
        shared_parent_id,
        Object::Dictionary(dictionary! {
            "FT" => "Tx",
            "T" => Object::String(b"SharedField".to_vec(), StringFormat::Literal),
            "V" => Object::String(b"SECRET_SHARED_VAL".to_vec(), StringFormat::Literal),
            "Kids" => vec![w1_id.into(), w2_id.into()],
        }),
    );

    // Safe annotation outside redaction box on page 1
    let safe_note_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![450.into(), 100.into(), 474.into(), 124.into()],
        "Contents" => Object::String(b"SAFE_OUTSIDE_NOTE".to_vec(), StringFormat::Literal),
        "P" => page1_id,
    });

    doc.objects.insert(
        page1_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id,
            "Contents" => c1,
            "Thumb" => thumb1_id,
            "Annots" => vec![note_id.into(), popup_id.into(), freetext_id.into(), solo_widget_id.into(), w1_id.into(), safe_note_id.into()],
        }),
    );
    doc.objects.insert(
        page2_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id,
            "Contents" => c2,
            "Thumb" => thumb2_id,
            "Annots" => vec![w2_id.into()],
        }),
    );
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page1_id.into(), page2_id.into()],
            "Count" => 2,
        }),
    );

    // /StructTreeRoot with /OBJR pointing to solo_widget_id and page-level /ActualText on page1 & page2
    let struct_p1_id = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "Form",
        "Pg" => page1_id,
        "ActualText" => Object::String(b"SECRET_STRUCT_PG1".to_vec(), StringFormat::Literal),
        "K" => dictionary! { "Type" => "OBJR", "Pg" => page1_id, "Obj" => solo_widget_id },
    });
    let struct_p2_id = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "P",
        "Pg" => page2_id,
        "ActualText" => Object::String(b"SAFE_STRUCT_PG2".to_vec(), StringFormat::Literal),
        "K" => 0i64,
    });
    let struct_root_id = doc.add_object(dictionary! {
        "Type" => "StructTreeRoot",
        "K" => vec![struct_p1_id.into(), struct_p2_id.into()],
    });

    let acro_id = doc.add_object(dictionary! {
        "Fields" => vec![solo_widget_id.into(), shared_parent_id.into()],
    });
    let root_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => acro_id,
        "StructTreeRoot" => struct_root_id,
    });
    doc.trailer.set(b"Root", root_id);

    let mut pdf_bytes = Vec::new();
    doc.save_to(&mut pdf_bytes).unwrap();

    let before_render = render_all_pages_and_text(&pdf_bytes, None);
    let mgr = DocumentManager::new();
    let info = mgr.open_bytes("annot_redact.pdf", pdf_bytes).unwrap();
    mgr.apply_redactions(
        &info.doc_id,
        0,
        &[NormRect {
            x: 50.0 / 595.0,
            y: (842.0 - 560.0) / 842.0,
            w: 200.0 / 595.0,
            h: 160.0 / 842.0,
        }],
        [0, 0, 0, 255],
    )
    .expect("apply_redactions with annots & AcroForm failed");

    let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
    let after_render = render_all_pages_and_text(&out, None);
    // Top header region of page 1 (well outside the redaction box and removed Popup) must stay pixel-identical!
    let rw = 595usize;
    for y in 0..200 {
        for x in 0..rw {
            let o = (y * rw + x) * 4;
            assert_eq!(
                before_render[0].1[o..o + 4],
                after_render[0].1[o..o + 4],
                "page 1 header pixel ({x},{y}) outside redaction box changed!"
            );
        }
    }
    for secret in [
        "SECRET_NOTE_BODY",
        "SECRET_FREETEXT_AP",
        "SECRET_FREETEXT_CONTENT",
        "SECRET_SOLO_AP",
        "SECRET_SOLO_FIELD_VAL",
        "SECRET_SHARED_VAL",
        "SECRET_STRUCT_PG1",
    ] {
        assert!(
            !pdf_contains_secret_string(&out, secret),
            "redacted annot/form/struct secret '{secret}' still present in output PDF!"
        );
    }

    assert!(pdf_contains_secret_string(&out, "SAFE_OUTSIDE_NOTE"), "outside note lost");
    assert!(pdf_contains_secret_string(&out, "SAFE_STRUCT_PG2"), "page 2 struct text lost");

    let out_doc = Document::load_mem(&out).unwrap();
    let out_pages = out_doc.get_pages();
    let out_p1 = *out_pages.get(&1).unwrap();
    let out_p2 = *out_pages.get(&2).unwrap();
    assert!(!out_doc.get_dictionary(out_p1).unwrap().has(b"Thumb"), "page 1 /Thumb must be removed");
    assert!(out_doc.get_dictionary(out_p2).unwrap().has(b"Thumb"), "page 2 /Thumb must remain");

    let p2_annots = out_doc.get_page_annotations(out_p2).unwrap();
    assert_eq!(p2_annots.len(), 1, "page 2 sibling widget must be preserved");
}

#[test]
fn test_l4_b_orphan_pattern_shading_resources_inheritance_convex_poly_and_strict_form() {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};

    // 1. Point 4 (B.6): Tiling /Pattern containing secret text + /Shading under redaction box
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let pat_res = dictionary! { "Font" => dictionary! { "F1" => font_id } };
        let pat_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "Pattern",
                "PatternType" => 1i64,
                "PaintType" => 1i64,
                "TilingType" => 1i64,
                "BBox" => vec![0.into(), 0.into(), 100.into(), 20.into()],
                "XStep" => 100i64,
                "YStep" => 20i64,
                "Resources" => pat_res,
            },
            b"BT /F1 10 Tf 2 4 Td (SECRET_PATTERN_TEXT) Tj ET".to_vec(),
        )));
        let fn_id = doc.add_object(dictionary! {
            "FunctionType" => 2i64,
            "Domain" => vec![0.into(), 1.into()],
            "C0" => vec![1.into(), 0.into(), 0.into()],
            "C1" => vec![0.into(), 0.into(), 1.into()],
            "N" => 1i64,
        });
        let sh_id = doc.add_object(dictionary! {
            "ShadingType" => 2i64,
            "ColorSpace" => "DeviceRGB",
            "Coords" => vec![50.into(), 500.into(), 150.into(), 500.into()],
            "Function" => fn_id,
            "BBox" => vec![50.into(), 480.into(), 150.into(), 520.into()],
            "Extend" => vec![true.into(), true.into()],
        });
        let res_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "Pattern" => dictionary! { "P1" => pat_id },
            "Shading" => dictionary! { "Sh1" => sh_id },
        });
        let content = b"q /Pattern cs /P1 scn 50 600 120 40 re f Q\nq 50 480 100 40 re W n /Sh1 sh Q\nBT /F1 14 Tf 50 100 Td (SAFE_BOTTOM_TEXT) Tj ET\n".to_vec();
        let cid = doc.add_object(Stream::new(Dictionary::new(), content));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id,
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("pat_sh.pdf", pdf).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect {
                x: 40.0 / 595.0,
                y: (842.0 - 660.0) / 842.0,
                w: 150.0 / 595.0,
                h: 200.0 / 842.0,
            }],
            [0, 0, 0, 255],
        )
        .expect("redaction over pattern + shading failed");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert!(
            !pdf_contains_secret_string(&out, "SECRET_PATTERN_TEXT"),
            "orphan Tiling /Pattern containing secret text survived in output PDF!"
        );
        let out_doc = Document::load_mem(&out).unwrap();
        let has_any_shading = out_doc.objects.values().any(|o| {
            o.as_dict()
                .ok()
                .is_some_and(|d| d.has(b"ShadingType"))
        });
        assert!(!has_any_shading, "orphan /Shading object survived in output PDF!");
        assert!(mgr.extract_page_text(&info.doc_id, 0).unwrap().contains("SAFE_BOTTOM_TEXT"));
    }

    // 2. Point 5 (B.2): /Pages parent defines /Resources /XObject /Im0 -> FormA,
    //    leaf Page defines its OWN /Resources /XObject /Im0 -> FormB.
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let form_a = doc.add_object(Object::Stream(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] },
            b"".to_vec(),
        )));
        let form_b = doc.add_object(Object::Stream(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] },
            b"".to_vec(),
        )));
        let parent_only = doc.add_object(Object::Stream(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] },
            b"".to_vec(),
        )));
        let parent_res = doc.add_object(dictionary! {
            "XObject" => dictionary! { "Im0" => form_a, "ParentOnly" => parent_only },
        });
        let page_res = doc.add_object(dictionary! {
            "XObject" => dictionary! { "Im0" => form_b },
        });
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => page_res,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
            "Resources" => parent_res,
        }));
        let xobjs = crate::compress::collect_page_xobjects(&doc, page_id);
        assert_eq!(
            xobjs.get(b"Im0".as_slice()).copied(),
            Some(form_b),
            "leaf page /Resources /Im0 must NOT be overwritten by parent /Pages /Resources!"
        );
        assert!(
            !xobjs.contains_key(b"ParentOnly".as_slice()),
            "leaf page with own /Resources must NOT inherit/mix parent /Resources entries!"
        );
    }

    // 3. Point 6 (B.7): Low-res 2x2 image scaled to 200x200pt rotated 45 deg; small redaction box
    //    strictly inside a single pixel (avoiding both center and all 4 pixel corners!)
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let img_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 2i64,
                "Height" => 2i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8i64,
            },
            vec![
                255, 0, 0, 255, 0, 0,
                255, 0, 0, 255, 0, 0,
            ],
        )));
        let res_id = doc.add_object(dictionary! {
            "XObject" => dictionary! { "Im0" => img_id },
        });
        let content = b"q 141.42135 141.42135 -141.42135 141.42135 300 300 cm /Im0 Do Q\n".to_vec();
        let cid = doc.add_object(Stream::new(Dictionary::new(), content));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 600.into()],
            "Resources" => res_id,
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("rot45_lowres.pdf", pdf).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect {
                x: 333.77 / 600.0,
                y: (600.0 - 373.71) / 600.0,
                w: 6.0 / 600.0,
                h: 6.0 / 600.0,
            }],
            [0, 0, 0, 255],
        )
        .expect("rot45 redaction failed");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let red_pixels_left = crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out.clone(), None)?;
            let p = crate::pdfium_ffi::OwnedPage::load(api, d.doc, 0)?;
            let n = unsafe { (api.fpdf_page_count_objects)(p.page) };
            let mut red_cnt = 0usize;
            for i in 0..n {
                let obj = unsafe { (api.fpdf_page_get_object)(p.page, i) };
                if unsafe { (api.fpdf_page_obj_get_type)(obj) } == crate::pdfium_ffi::FPDF_PAGEOBJ_IMAGE {
                    let bmp = unsafe { (api.fpdf_image_obj_get_bitmap)(obj) };
                    assert!(!bmp.is_null());
                    let w = unsafe { (api.fpdf_bitmap_get_width)(bmp) } as usize;
                    let h = unsafe { (api.fpdf_bitmap_get_height)(bmp) } as usize;
                    let stride = unsafe { (api.fpdf_bitmap_get_stride)(bmp) } as usize;
                    let fmt = unsafe { (api.fpdf_bitmap_get_format)(bmp) };
                    let bpp = match fmt { 1 => 1, 2 => 3, _ => 4 };
                    let ptr = unsafe { (api.fpdf_bitmap_get_buffer)(bmp) } as *const u8;
                    for y in 0..h {
                        let row = unsafe { std::slice::from_raw_parts(ptr.add(y * stride), stride) };
                        for x in 0..w {
                            let r = if bpp >= 3 { row[x * bpp + 2] } else { row[x] };
                            if r > 200 { red_cnt += 1; }
                        }
                    }
                    unsafe { (api.fpdf_bitmap_destroy)(bmp) };
                }
            }
            Ok(red_cnt)
        })
        .unwrap();
        assert!(
            red_pixels_left <= 3,
            "rotated low-res pixel containing interior redaction box was NOT scrubbed (still {red_pixels_left}/4 red pixels)!"
        );
    }

    // 4. Point 7 (B.3): Fake Form with BBox [0 0 1 1] and /XObject /Fg, PLUS altered `cm` inside Form stream
    {
        let single = build_two_corner_scan_clean_pdf();
        let mut doc = Document::load_mem(&single).unwrap();
        let p1 = *doc.get_pages().get(&1).unwrap();
        let xobjs = crate::compress::collect_page_xobjects(&doc, p1);
        let (_, &form_id) = xobjs.iter().next().unwrap();
        if let Ok(Object::Stream(ref mut fs)) = doc.get_object_mut(form_id) {
            fs.dict.remove(b"RustPDFScanClean");
            fs.content = b"q 0.5 0 0 0.5 0.25 0.25 cm 0 g /Fg Do Q".to_vec();
            fs.dict.set("Length", fs.content.len() as i64);
            fs.dict.remove(b"Filter");
        }
        let mut fake_bytes = Vec::new();
        doc.save_to(&mut fake_bytes).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("fake_sc_form.pdf", fake_bytes).unwrap();
        let res = mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect { x: 0.2, y: 0.2, w: 0.5, h: 0.5 }],
            [0, 0, 0, 255],
        );
        assert!(
            res.is_err() && format!("{:?}", res.err()).contains("REDACT_NESTED"),
            "Form with altered content stream (extra cm) must be rejected as REDACT_NESTED!"
        );
    }
}

#[test]
fn test_l4_b_no_content_rewrite_bx_ex_comment_and_compressed_bi() {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};

    let single = build_two_corner_scan_clean_pdf();
    let mut doc = Document::load_mem(&single).unwrap();
    let p1 = *doc.get_pages().get(&1).unwrap();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let res_obj = doc.get_dictionary(p1).unwrap().get(b"Resources").unwrap().clone();
    match res_obj {
        Object::Reference(rid) => {
            doc.get_dictionary_mut(rid).unwrap().set("Font", dictionary! { "F1" => font_id });
        }
        Object::Dictionary(mut rd) => {
            rd.set("Font", dictionary! { "F1" => font_id });
            doc.get_dictionary_mut(p1).unwrap().set("Resources", Object::Dictionary(rd));
        }
        _ => panic!(),
    }
    let mut content = doc.get_page_content(p1);
    content.extend_from_slice(
        b"\nq 10 0 0 10 260 20 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /Fl ID \x78\x9c\x63\x60\x00\x00\x00\x03\x00\x01 EI Q\n\
          BX 1 2 custom_op_foo EX\n\
          BT /F1 14 % comment between operand and operator\nTf 200 40 Td (SURVIVE_AFTER_BX_EX) Tj ET\n",
    );
    let cid = doc.add_object(Stream::new(Dictionary::new(), content));
    doc.get_dictionary_mut(p1).unwrap().set("Contents", Object::Reference(cid));
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();

    let mgr = DocumentManager::new();
    let info = mgr.open_bytes("bx_ex_scan.pdf", bytes).unwrap();
    assert!(mgr.extract_page_text(&info.doc_id, 0).unwrap().contains("SURVIVE_AFTER_BX_EX"));
    mgr.apply_redactions(
        &info.doc_id,
        0,
        &[NormRect { x: 0.08, y: 0.08, w: 0.30, h: 0.25 }],
        [0, 0, 0, 255],
    )
    .expect("redaction on Scan Clean page with BX/EX, inline comment, and compressed BI must succeed!");
    let txt_after = mgr.extract_page_text(&info.doc_id, 0).unwrap();
    assert!(
        txt_after.contains("SURVIVE_AFTER_BX_EX"),
        "text after BX/EX and inline comment was truncated! got: {txt_after:?}"
    );
    let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
    let out_doc = Document::load_mem(&out).unwrap();
    let forms = page_scan_clean_form_streams(&out_doc, 1);
    assert_eq!(forms.len(), 1);
    let Object::Stream(fs) = out_doc.get_object(forms[0].0).unwrap() else { panic!() };
    let (tl, _) = count_image_region_markers(&out_doc, fs, 0.11, 0.11, 0.34, 0.24);
    let (br, _) = count_image_region_markers(&out_doc, fs, 0.66, 0.66, 0.89, 0.79);
    assert_eq!(tl, 0, "top-left secret ink survived in Scan Clean Form");
    assert!(br > 100, "bottom-right safe ink was lost");
}

#[test]
fn test_l4_b_shared_top_level_image_explicit_mask_and_invisible_objects() {
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};

    // 1. B1: Top-level Image XObject shared across 2 pages AND drawn twice on 1 page
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let mut rgb = vec![0u8; 40 * 40 * 3];
        for y in 0..40 {
            for x in 0..40 {
                let idx = (y * 40 + x) * 3;
                if (4..16).contains(&x) && (4..16).contains(&y) {
                    rgb[idx] = 250; rgb[idx + 1] = 10; rgb[idx + 2] = 10;
                } else {
                    rgb[idx] = 20; rgb[idx + 1] = 60; rgb[idx + 2] = 220;
                }
            }
        }
        let img_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 40i64,
                "Height" => 40i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8i64,
            },
            rgb,
        )));
        let res_id = doc.add_object(dictionary! { "XObject" => dictionary! { "Im1" => img_id } });
        let c1 = doc.add_object(Stream::new(
            Dictionary::new(),
            b"q 200 0 0 200 50 400 cm /Im1 Do Q\nq 200 0 0 200 320 400 cm /Im1 Do Q\n".to_vec(),
        ));
        let c2 = doc.add_object(Stream::new(
            Dictionary::new(),
            b"q 200 0 0 200 50 400 cm /Im1 Do Q\n".to_vec(),
        ));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Resources" => res_id, "Contents" => c1,
        });
        let p2 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Resources" => res_id, "Contents" => c2,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let before = render_all_pages_and_text(&pdf, None);
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("shared_img.pdf", pdf).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect {
                x: 60.0 / 600.0,
                y: (800.0 - 590.0) / 800.0,
                w: 80.0 / 600.0,
                h: 80.0 / 800.0,
            }],
            [0, 0, 0, 255],
        )
        .expect("redacting shared top-level image failed");
        let after = render_all_pages_and_text(&mgr.get_raw_bytes(&info.doc_id).unwrap(), None);
        assert_eq!(after[1].1, before[1].1, "B1: redacting shared image on Page 1 corrupted Page 2!");
        let w = 600usize;
        let h = 800usize;
        let mut right_diff = 0usize;
        for y in 0..h {
            for x in 300..w {
                let o = (y * w + x) * 4;
                if before[0].1[o..o + 4] != after[0].1[o..o + 4] {
                    right_diff += 1;
                }
            }
        }
        assert_eq!(right_diff, 0, "B1: redacting left draw of /Im1 corrupted right draw on same page ({right_diff} px differed)!");

        // Single-page non-shared case: when NO other page/draw uses `/Im1`, the original unredacted
        // image stream with the red square must be completely purged from every object in the file!
        let mut sdoc = Document::with_version("1.7");
        let spages = sdoc.new_object_id();
        let mut srgb = vec![0u8; 40 * 40 * 3];
        for y in 0..40 {
            for x in 0..40 {
                let idx = (y * 40 + x) * 3;
                if (4..16).contains(&x) && (4..16).contains(&y) {
                    srgb[idx] = 250; srgb[idx + 1] = 10; srgb[idx + 2] = 10;
                } else {
                    srgb[idx] = 20; srgb[idx + 1] = 60; srgb[idx + 2] = 220;
                }
            }
        }
        let simg = sdoc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => 40i64, "Height" => 40i64,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
            },
            srgb,
        )));
        let sres = sdoc.add_object(dictionary! { "XObject" => dictionary! { "ImSolo" => simg } });
        let sc = sdoc.add_object(Stream::new(Dictionary::new(), b"q 200 0 0 200 50 400 cm /ImSolo Do Q\n".to_vec()));
        let sp = sdoc.add_object(dictionary! {
            "Type" => "Page", "Parent" => spages,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Resources" => sres, "Contents" => sc,
        });
        sdoc.objects.insert(spages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![sp.into()], "Count" => 1 }));
        let sroot = sdoc.add_object(dictionary! { "Type" => "Catalog", "Pages" => spages });
        sdoc.trailer.set(b"Root", sroot);
        let mut spdf = Vec::new();
        sdoc.save_to(&mut spdf).unwrap();
        let smgr = DocumentManager::new();
        let sinfo = smgr.open_bytes("solo_img.pdf", spdf).unwrap();
        smgr.apply_redactions(
            &sinfo.doc_id,
            0,
            &[NormRect { x: 60.0 / 600.0, y: (800.0 - 590.0) / 800.0, w: 80.0 / 600.0, h: 80.0 / 800.0 }],
            [0, 0, 0, 255],
        )
        .unwrap();
        let sout = smgr.get_raw_bytes(&sinfo.doc_id).unwrap();
        let sldoc = Document::load_mem(&sout).unwrap();
        for obj in sldoc.objects.values() {
            if let Object::Stream(s) = obj {
                if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image".as_slice()) {
                    let raw = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                    let red_cnt = raw.chunks_exact(3).filter(|c| c[0] > 220 && c[1] < 40 && c[2] < 40).count();
                    assert_eq!(red_cnt, 0, "B1 solo image: original unredacted red pixels survived in an image stream!");
                }
            }
        }
    }

    // 2. B2: Image with explicit 1-bit `/Mask` stream encoding a secret pattern
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let rgb = vec![0u8, 180, 0].repeat(32 * 32);
        let mut mask_bits = vec![0u8; 32 * 4];
        for y in 4..12 {
            for b in 0..4 {
                mask_bits[y * 4 + b] = 0xA5;
            }
        }
        for y in 20..28 {
            for b in 0..4 {
                mask_bits[y * 4 + b] = 0xFF;
            }
        }
        let mask_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 32i64,
                "Height" => 32i64,
                "ImageMask" => true,
                "BitsPerComponent" => 1i64,
            },
            mask_bits,
        )));
        let img_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 32i64,
                "Height" => 32i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8i64,
                "Mask" => mask_id,
            },
            rgb,
        )));
        let res_id = doc.add_object(dictionary! { "XObject" => dictionary! { "ImM" => img_id } });
        let c1 = doc.add_object(Stream::new(
            Dictionary::new(),
            b"q 200 0 0 200 100 300 cm /ImM Do Q\n".to_vec(),
        ));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 600.into()],
            "Resources" => res_id, "Contents" => c1,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let before_mask_render = render_all_pages_and_text(&pdf, None);
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("explicit_mask.pdf", pdf).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect {
                x: 95.0 / 600.0,
                y: (600.0 - 505.0) / 600.0,
                w: 210.0 / 600.0,
                h: 110.0 / 600.0,
            }],
            [0, 0, 0, 255],
        )
        .expect("redaction on explicit /Mask image failed");
        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let after_mask_render = render_all_pages_and_text(&out, None);
        // Bottom half of the masked image (PDF y in [300..390] -> screen y in [210..300]) must render identically!
        for y in 210..300 {
            for x in 100..300 {
                let o = (y * 600 + x) * 4;
                assert_eq!(
                    before_mask_render[0].1[o..o + 4],
                    after_mask_render[0].1[o..o + 4],
                    "B2: untouched lower half of explicit-/Mask image changed at ({x},{y})!"
                );
            }
        }
        let out_doc = Document::load_mem(&out).unwrap();
        for obj in out_doc.objects.values() {
            if let Object::Stream(s) = obj {
                let raw = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                assert!(
                    !raw.windows(8).any(|w| w == [0xA5; 8]),
                    "B2: original explicit 1-bit /Mask stream survived unredacted in output PDF!"
                );
            }
        }
    }

    // 3. Point 9 + B3: Invisible objects (whitespace-only text, 1-point path `0 0 m n`,
    //    unbounded Shading clipped in bottom corner, singular-matrix image under redaction box)
    {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let img_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => 2i64, "Height" => 2i64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
            },
            vec![128u8; 4],
        )));
        let fn_id = doc.add_object(dictionary! {
            "FunctionType" => 2i64, "Domain" => vec![0.into(), 1.into()],
            "C0" => vec![0.into(), 1.into(), 0.into()],
            "C1" => vec![0.into(), 0.into(), 1.into()],
            "N" => 1i64,
        });
        let sh_id = doc.add_object(dictionary! {
            "ShadingType" => 2i64, "ColorSpace" => "DeviceRGB",
            "Coords" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Function" => fn_id,
        });
        let res_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Im0" => img_id },
            "Shading" => dictionary! { "Sh0" => sh_id },
        });
        let content = b"BT /F1 12 Tf 50 500 Td (   ) Tj ET\n\
            0 0 m n\n\
            q 10 10 80 80 re W n /Sh0 sh Q\n\
            q 0 0 0 0 100 700 cm /Im0 Do Q\n\
            BT /F1 14 Tf 80 700 Td (SECRET_NEAR_INVIS) Tj ET\n\
            BT /F1 14 Tf 80 300 Td (SAFE_TEXT_OUTSIDE) Tj ET\n".to_vec();
        let cid = doc.add_object(Stream::new(Dictionary::new(), content));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id, "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("invis_objs.pdf", pdf).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 730.0) / 842.0,
                w: 220.0 / 595.0,
                h: 60.0 / 842.0,
            }],
            [0, 0, 0, 255],
        )
        .expect("invisible objects (whitespace text, 1-pt path, unbounded shading, singular image) must NOT fail redaction!");
        let txt = mgr.extract_page_text(&info.doc_id, 0).unwrap();
        assert!(!txt.contains("SECRET_NEAR_INVIS"));
        assert!(txt.contains("SAFE_TEXT_OUTSIDE"));
    }
}

// =========================================================================
// Lượt 4 — Nhóm C: Digital Signatures (points 24, 25, 26, 27, 29, 30)
// =========================================================================

fn build_two_color_stamp_png() -> Vec<u8> {
        let w = 120u32;
        let h = 60u32;
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let px = if y < h / 2 {
                    image::Rgba([230, 20, 20, 255]) // bright RED top half
                } else {
                    image::Rgba([20, 220, 30, 255]) // bright GREEN bottom half (distinct from blue box border)
                };
                img.put_pixel(x, y, px);
            }
        }
        let mut buf = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut buf);
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        buf
    }

    #[cfg(windows)]
    #[test]
    fn test_l4_c_point24_byterange_gap_mismatch_rejected() {
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        // 1. Build base PDF containing a decoy hex string `<1122334455667788>` in /Info
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let cid = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 14 Tf 72 720 Td (Original Contract) Tj ET\n".to_vec(),
        ));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        let info_id = doc.add_object(dictionary! {
            "Decoy" => Object::String(vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88], StringFormat::Hexadecimal),
        });
        doc.trailer.set(b"Root", root_id);
        doc.trailer.set(b"Info", info_id);
        let mut base_pdf = Vec::new();
        doc.save_to(&mut base_pdf).unwrap();

        let decoy_needle = b"<1122334455667788>";
        let decoy_start = base_pdf
            .windows(decoy_needle.len())
            .position(|w| w == decoy_needle)
            .expect("decoy hex string must appear in base_pdf");
        let decoy_end = decoy_start + decoy_needle.len();
        let l1 = decoy_start;
        let o2 = decoy_end;
        let l2 = base_pdf.len() - decoy_end;

        // Compute a genuine detached CMS signature over [0..l1] || [o2..base_pdf.len()]!
        let real_der = crate::signing::sign_detached_for_test(
            "Point24 Forger",
            &base_pdf[0..l1],
            &base_pdf[o2..o2 + l2],
        )
        .expect("sign_detached_for_test");

        // Append an incremental update containing /Type /Sig whose /ByteRange points at the DECOY gap
        // while /Contents holds `real_der` (completely different bytes from the decoy gap!).
        let prev_doc = Document::load_mem(&base_pdf).unwrap();
        let mut inc = lopdf::IncrementalDocument::create_from(base_pdf.clone(), prev_doc);
        let page_id = *inc.get_prev_documents().get_pages().get(&1).unwrap();
        let sig_id = inc.new_document.add_object(dictionary! {
            "Type" => "Sig",
            "Filter" => "Adobe.PPKLite",
            "SubFilter" => "adbe.pkcs7.detached",
            "Name" => Object::String(b"Point24 Forger".to_vec(), StringFormat::Literal),
            "ByteRange" => vec![
                Object::Integer(0),
                Object::Integer(l1 as i64),
                Object::Integer(o2 as i64),
                Object::Integer(l2 as i64),
            ],
            "Contents" => Object::String(real_der, StringFormat::Hexadecimal),
        });
        let widget_id = inc.new_document.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
            "T" => Object::String(b"ForgedGapSig".to_vec(), StringFormat::Literal),
            "V" => sig_id, "P" => page_id,
            "Rect" => vec![50.into(), 50.into(), 200.into(), 100.into()],
            "F" => 132i64,
        });
        inc.opt_clone_object_to_new_document(page_id).unwrap();
        inc.new_document
            .get_dictionary_mut(page_id)
            .unwrap()
            .set(b"Annots", vec![widget_id.into()]);
        let acro_id = inc.new_document.add_object(dictionary! {
            "Fields" => vec![widget_id.into()],
            "SigFlags" => 3i64,
        });
        inc.opt_clone_object_to_new_document(root_id).unwrap();
        inc.new_document
            .get_dictionary_mut(root_id)
            .unwrap()
            .set(b"AcroForm", acro_id);
        let mut forged_pdf = Vec::new();
        inc.save_to(&mut forged_pdf).unwrap();

        let sigs = crate::signing::verify_pdf_signatures(&forged_pdf).expect("verify forged");
        assert_eq!(sigs.len(), 1);
        assert!(
            !sigs[0].byte_range_valid,
            "Point 24: ByteRange gap mismatching /Contents MUST be rejected (got {:?})",
            sigs[0]
        );
        assert_eq!(sigs[0].status_detail, "invalid_byte_range");
    }

    #[cfg(windows)]
    #[test]
    fn test_l4_c_point25_shadow_attacks_and_encrypted_verify() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        let make_sign_req = |label: &str, rect: NormRect| SignPdfReq {
            source: SignCertSource::SelfSigned {
                common_name: label.to_string(),
            },
            page_index: 0,
            rect,
            signer_label: label.to_string(),
            reason: "Approve".to_string(),
            location: "VN".to_string(),
            stamp_png_bytes: None,
        };

        // Helper: create signed 1-page PDF (optional custom page content)
        let build_and_sign = |content: &[u8]| -> Vec<u8> {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), content.to_vec()));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root_id);
            let mut base = Vec::new();
            doc.save_to(&mut base).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("base.pdf", base).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Signer 1", NormRect { x: 0.08, y: 0.78, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            mgr.get_raw_bytes(&info.doc_id).unwrap()
        };

        let signed1 = build_and_sign(b"BT /F1 14 Tf 72 720 Td (Original Terms) Tj ET\n");

        // (25.1a) Shadow Attack: add a NEW visible non-sig form widget (/FT /Tx) with /AP covering page, then sign again
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            let page_id = *inc.get_prev_documents().get_pages().get(&1).unwrap();
            let ap_stream = inc.new_document.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 500.into(), 700.into()],
                },
                b"1 1 1 rg 0 0 500 700 re f\n".to_vec(),
            )));
            let fake_widget = inc.new_document.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::String(b"ShadowOverlay".to_vec(), StringFormat::Literal),
                "Rect" => vec![20.into(), 20.into(), 520.into(), 720.into()],
                "P" => page_id,
                "AP" => dictionary! { "N" => ap_stream },
            });
            inc.opt_clone_object_to_new_document(page_id).unwrap();
            let mut annots = inc
                .get_prev_documents()
                .get_dictionary(page_id)
                .ok()
                .and_then(|d| d.get(b"Annots").ok())
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            annots.push(fake_widget.into());
            inc.new_document
                .get_dictionary_mut(page_id)
                .unwrap()
                .set(b"Annots", annots);
            let mut attacked = Vec::new();
            inc.save_to(&mut attacked).unwrap();
            // Follow with a valid 2nd signature so sig[0] would be classified as subsequent_signatures if vulnerable
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("shadow_widget.pdf", attacked).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Signer 2", NormRect { x: 0.55, y: 0.78, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "content_modified",
                "25.1a: visible non-sig form widget shadow attack MUST be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (25.1b) Oversized /FT /Sig widget (> 50% page area)
        {
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("oversize_sig.pdf", signed1.clone()).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Big Sig", NormRect { x: 0.05, y: 0.05, w: 0.85, h: 0.85 }),
            )
            .unwrap();
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "content_modified",
                "25.1b: /FT /Sig widget covering >50% page MUST be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (25.2a) /Catalog /OCProperties modified
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let root_id = prev.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            inc.opt_clone_object_to_new_document(root_id).unwrap();
            inc.new_document
                .get_dictionary_mut(root_id)
                .unwrap()
                .set(b"OCProperties", dictionary! { "OCGs" => Vec::<Object>::new() });
            let mut attacked = Vec::new();
            inc.save_to(&mut attacked).unwrap();
            let sigs = crate::signing::verify_pdf_signatures(&attacked).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "content_modified",
                "25.2a: /OCProperties modification MUST be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (25.2b) /AcroForm /NeedAppearances true (Lượt 5 A7: toggling NeedAppearances is NOT content_modified)
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let root_id = prev.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let acro_ref = prev
                .get_dictionary(root_id)
                .unwrap()
                .get(b"AcroForm")
                .unwrap()
                .as_reference()
                .unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            inc.opt_clone_object_to_new_document(acro_ref).unwrap();
            inc.new_document
                .get_dictionary_mut(acro_ref)
                .unwrap()
                .set(b"NeedAppearances", true);
            let mut attacked = Vec::new();
            inc.save_to(&mut attacked).unwrap();
            let sigs = crate::signing::verify_pdf_signatures(&attacked).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "unsigned_updates",
                "25.2b (updated for L5 A7): /NeedAppearances change must NOT be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (25.2c) Page /UserUnit, /TrimBox, /Group changes
        for (key, val) in [
            (b"UserUnit".as_slice(), Object::Real(2.0)),
            (
                b"TrimBox".as_slice(),
                Object::Array(vec![10.into(), 10.into(), 500.into(), 700.into()]),
            ),
            (
                b"Group".as_slice(),
                Object::Dictionary(dictionary! { "Type" => "Group", "S" => "Transparency" }),
            ),
        ] {
            let prev = Document::load_mem(&signed1).unwrap();
            let page_id = *prev.get_pages().get(&1).unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            inc.opt_clone_object_to_new_document(page_id).unwrap();
            inc.new_document
                .get_dictionary_mut(page_id)
                .unwrap()
                .set(key, val);
            let mut attacked = Vec::new();
            inc.save_to(&mut attacked).unwrap();
            let sigs = crate::signing::verify_pdf_signatures(&attacked).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes,
                "content_modified",
                "25.2c: changing /{} MUST be content_modified, got {:?}",
                String::from_utf8_lossy(key),
                sigs[0]
            );
        }

        // (25.2d) Newly added /Resources key referenced by original page /Contents
        {
            let signed_with_ref = build_and_sign(
                b"BT /F1 14 Tf 72 720 Td (Original) Tj ET\nq /FmAttack Do Q\n",
            );
            let prev = Document::load_mem(&signed_with_ref).unwrap();
            let page_id = *prev.get_pages().get(&1).unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed_with_ref.clone(), prev);
            let fake_form = inc.new_document.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                },
                b"1 1 1 rg 0 0 595 842 re f\n".to_vec(),
            )));
            inc.opt_clone_object_to_new_document(page_id).unwrap();
            let res_obj = inc
                .get_prev_documents()
                .get_dictionary(page_id)
                .unwrap()
                .get(b"Resources")
                .unwrap()
                .clone();
            let mut res_dict = match res_obj {
                Object::Reference(rid) => inc
                    .get_prev_documents()
                    .get_dictionary(rid)
                    .unwrap()
                    .clone(),
                Object::Dictionary(d) => d,
                _ => lopdf::Dictionary::new(),
            };
            res_dict.set(b"XObject", dictionary! { "FmAttack" => fake_form });
            inc.new_document
                .get_dictionary_mut(page_id)
                .unwrap()
                .set(b"Resources", res_dict);
            let mut attacked = Vec::new();
            inc.save_to(&mut attacked).unwrap();
            let sigs = crate::signing::verify_pdf_signatures(&attacked).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "content_modified",
                "25.2d: adding used /Resources key /FmAttack MUST be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (25.3a) Encrypted signed PDF with indirect /ID + content tampering after signing ->
        // `load_lopdf_for_verify` must decrypt via `load_lopdf_decrypted`, preserve /Location metadata,
        // and classify post-sign content modification as "content_modified"!
        {
            let plain = build_plain_text_and_image_pdf();
            let enc_direct = crate::security::encrypt_pdf_bytes(&plain, "sigpw25", "sigpw25").unwrap();
            let enc_indirect = make_indirect_file_id_pdf(&enc_direct);
            let mgr = DocumentManager::new();
            let info = mgr
                .open_detached_bytes(
                    enc_indirect,
                    "enc_ind_sig.pdf".into(),
                    None,
                    false,
                    Some("sigpw25".into()),
                )
                .unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Enc Signer", NormRect { x: 0.08, y: 0.78, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            // Tamper with page content via insert_rect_object (PDFium saves incrementally, preserving encryption)
            mgr.insert_rect_object(
                &info.doc_id,
                0,
                NormRect { x: 0.2, y: 0.2, w: 0.2, h: 0.1 },
                [255, 0, 0, 255],
                [0, 0, 0, 255],
                1.0,
            )
            .unwrap();
            let tampered_enc = mgr.get_raw_bytes(&info.doc_id).unwrap();
            // Also verify indirect-/ID trailer variant so plain lopdf load_mem_with_options fails!
            let tampered_enc_ind = make_indirect_file_id_pdf(&tampered_enc);
            let sigs = crate::pdfium_ffi::with_pdfium(|api| {
                let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(
                    api,
                    tampered_enc_ind.clone(),
                    Some("sigpw25"),
                )?;
                crate::signing::verify_pdf_signatures_with_doc_pw(
                    api,
                    &doc,
                    &tampered_enc_ind,
                    Some("sigpw25"),
                )
            })
            .unwrap();
            assert_eq!(sigs.len(), 1);
            assert_eq!(
                sigs[0].location, "VN",
                "25.3a: load_lopdf_for_verify must recover lopdf metadata (/Location) on indirect-/ID encrypted PDF"
            );
            assert_eq!(
                sigs[0].subsequent_changes, "content_modified",
                "25.3a: tampered encrypted PDF with indirect /ID MUST be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (25.3b) When `load_lopdf_for_verify` cannot parse/decrypt the updated PDF (returns None),
        // Lượt 5 A7 reverts to 5129c35 behavior: report "unsigned_updates" / "valid_partial_revision"
        // rather than falsely claiming "content_modified".
        {
            let plain = build_plain_text_and_image_pdf();
            let enc = crate::security::encrypt_pdf_bytes(&plain, "sigpw25b", "sigpw25b").unwrap();
            let mgr = DocumentManager::new();
            let info = mgr
                .open_detached_bytes(
                    enc,
                    "enc_unreadable_lopdf.pdf".into(),
                    None,
                    false,
                    Some("sigpw25b".into()),
                )
                .unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Enc Signer B", NormRect { x: 0.08, y: 0.78, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            let mut updated_enc = mgr.get_raw_bytes(&info.doc_id).unwrap();
            // Append non-whitespace trailing update so covers_whole_document == false
            updated_enc.extend_from_slice(b"\n% trailing update\n%%EOF\n");
            // Open with PDFium using the password, but pass password=None to verify_pdf_signatures_with_doc_pw
            // so `load_lopdf_for_verify` returns None (simulating any encryption/structure lopdf cannot read).
            let sigs = crate::pdfium_ffi::with_pdfium(|api| {
                let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(
                    api,
                    updated_enc.clone(),
                    Some("sigpw25b"),
                )?;
                crate::signing::verify_pdf_signatures_with_doc_pw(api, &doc, &updated_enc, None)
            })
            .unwrap();
            assert_eq!(sigs.len(), 1);
            assert_eq!(
                sigs[0].subsequent_changes, "unsigned_updates",
                "25.3b (updated for L5 A7): unreadable lopdf diff must report unsigned_updates, got {:?}",
                sigs[0]
            );
            assert_eq!(sigs[0].status_detail, "valid_partial_revision");
        }
    }

    #[cfg(windows)]
    #[test]
    fn test_l4_c_point26_placeholder_collision_in_reason_and_body() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        let placeholder_str = "[0 1000000000 1000000000 1000000000]";
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let content = format!(
            "BT /F1 12 Tf 72 720 Td ({}) Tj ET\n",
            placeholder_str
        )
        .into_bytes();
        let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), content));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        let info_id = doc.add_object(dictionary! {
            "Subject" => Object::String(placeholder_str.as_bytes().to_vec(), StringFormat::Literal),
            "DummyHex" => Object::String(vec![0u8; 16384], StringFormat::Hexadecimal),
        });
        doc.trailer.set(b"Root", root_id);
        doc.trailer.set(b"Info", info_id);
        let mut base = Vec::new();
        doc.save_to(&mut base).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("collision.pdf", base).unwrap();

        // First-time sign with placeholder literal inside Reason, Location, AND Signer label!
        mgr.sign_pdf(
            &info.doc_id,
            &SignPdfReq {
                source: SignCertSource::SelfSigned {
                    common_name: "Collision Signer 1".to_string(),
                },
                page_index: 0,
                rect: NormRect { x: 0.08, y: 0.78, w: 0.35, h: 0.09 },
                signer_label: placeholder_str.to_string(),
                reason: placeholder_str.to_string(),
                location: placeholder_str.to_string(),
                stamp_png_bytes: None,
            },
        )
        .expect("Point 26: first sign with placeholder in Reason/body must succeed");

        let sigs1 = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs1.len(), 1);
        assert!(
            sigs1[0].byte_range_valid && sigs1[0].crypto_valid && sigs1[0].covers_whole_document,
            "Point 26: first signature must verify cleanly, got {:?}",
            sigs1[0]
        );
        assert_eq!(sigs1[0].reason, placeholder_str);
        assert_eq!(sigs1[0].location, placeholder_str);

        // Second (incremental) sign ALSO with placeholder literal inside Reason!
        mgr.sign_pdf(
            &info.doc_id,
            &SignPdfReq {
                source: SignCertSource::SelfSigned {
                    common_name: "Collision Signer 2".to_string(),
                },
                page_index: 0,
                rect: NormRect { x: 0.52, y: 0.78, w: 0.35, h: 0.09 },
                signer_label: "Signer 2".to_string(),
                reason: placeholder_str.to_string(),
                location: placeholder_str.to_string(),
                stamp_png_bytes: None,
            },
        )
        .expect("Point 26: incremental sign with placeholder in Reason must succeed");

        let sigs2 = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
        assert_eq!(sigs2.len(), 2);
        assert!(sigs2[0].byte_range_valid && sigs2[0].crypto_valid);
        assert_eq!(sigs2[0].subsequent_changes, "subsequent_signatures");
        assert!(
            sigs2[1].byte_range_valid && sigs2[1].crypto_valid && sigs2[1].covers_whole_document,
            "Point 26: second signature must verify cleanly, got {:?}",
            sigs2[1]
        );
        assert_eq!(sigs2[1].reason, placeholder_str);
    }

    #[cfg(windows)]
    #[test]
    fn test_l4_c_point27_first_sign_preserves_indirect_acroform_fields() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        for direct_acro in [false, true] {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let cid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"BT /F1 12 Tf 72 720 Td (Form Doc) Tj ET\n".to_vec(),
            ));
            let p1 = doc.new_object_id();
            let existing_field = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::String(b"ExistingField".to_vec(), StringFormat::Literal),
                "V" => Object::String(b"KeepMe".to_vec(), StringFormat::Literal),
                "P" => p1,
                "Rect" => vec![72.into(), 600.into(), 250.into(), 630.into()],
            });
            doc.objects.insert(
                p1,
                Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                    "Contents" => cid,
                    "Annots" => vec![existing_field.into()],
                }),
            );
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let fields_arr_id = doc.add_object(Object::Array(vec![existing_field.into()]));
            let acro_dict = dictionary! { "Fields" => fields_arr_id };
            let acro_val = if direct_acro {
                Object::Dictionary(acro_dict)
            } else {
                Object::Reference(doc.add_object(acro_dict))
            };
            let root_id = doc.add_object(dictionary! {
                "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro_val,
            });
            doc.trailer.set(b"Root", root_id);
            let mut base = Vec::new();
            doc.save_to(&mut base).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("indirect_fields.pdf", base).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &SignPdfReq {
                    source: SignCertSource::SelfSigned {
                        common_name: "Form Signer".to_string(),
                    },
                    page_index: 0,
                    rect: NormRect { x: 0.1, y: 0.78, w: 0.30, h: 0.08 },
                    signer_label: "Form Signer".to_string(),
                    reason: String::new(),
                    location: String::new(),
                    stamp_png_bytes: None,
                },
            )
            .unwrap();
            let signed = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let lo = Document::load_mem(&signed).unwrap();
            let rid = lo.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let acro_obj = lo.get_dictionary(rid).unwrap().get(b"AcroForm").unwrap();
            let acro_d = match acro_obj {
                Object::Reference(id) => lo.get_dictionary(*id).unwrap(),
                Object::Dictionary(d) => d,
                _ => panic!("missing AcroForm"),
            };
            let fields_obj = acro_d.get(b"Fields").unwrap();
            let fields_arr = match fields_obj {
                Object::Reference(id) => lo.get_object(*id).unwrap().as_array().unwrap(),
                Object::Array(a) => a,
                _ => panic!("missing Fields array"),
            };
            let names: Vec<String> = fields_arr
                .iter()
                .filter_map(|it| {
                    let d = match it {
                        Object::Reference(id) => lo.get_dictionary(*id).ok()?,
                        Object::Dictionary(d) => d,
                        _ => return None,
                    };
                    d.get(b"T").ok().and_then(|o| o.as_str().ok()).map(|b| String::from_utf8_lossy(b).to_string())
                })
                .collect();
            assert!(
                names.iter().any(|n| n == "ExistingField"),
                "Point 27 (direct_acro={direct_acro}): ExistingField was dropped from /AcroForm /Fields! Got {:?}",
                names
            );
            assert!(
                names.len() >= 2,
                "Point 27 (direct_acro={direct_acro}): expected >= 2 fields, got {:?}",
                names
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn test_l4_c_point29_rotated_page_stamp_upright_first_and_incremental() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream};

        let stamp_png = build_two_color_stamp_png();
        for rot in [0i64, 90, 180, 270] {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), Vec::new()));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Rotate" => rot,
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root_id);
            let mut base = Vec::new();
            doc.save_to(&mut base).unwrap();

            let rect1 = NormRect { x: 0.10, y: 0.10, w: 0.55, h: 0.16 };
            let rect2 = NormRect { x: 0.10, y: 0.45, w: 0.55, h: 0.16 };

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("rot_sign.pdf", base).unwrap();
            // First-time sign
            mgr.sign_pdf(
                &info.doc_id,
                &SignPdfReq {
                    source: SignCertSource::SelfSigned { common_name: "Rot Signer 1".to_string() },
                    page_index: 0,
                    rect: rect1,
                    signer_label: "Rot Signer 1".to_string(),
                    reason: "Check".to_string(),
                    location: "VN".to_string(),
                    stamp_png_bytes: Some(stamp_png.clone()),
                },
            )
            .unwrap();
            // Incremental 2nd sign
            mgr.sign_pdf(
                &info.doc_id,
                &SignPdfReq {
                    source: SignCertSource::SelfSigned { common_name: "Rot Signer 2".to_string() },
                    page_index: 0,
                    rect: rect2,
                    signer_label: "Rot Signer 2".to_string(),
                    reason: "Check 2".to_string(),
                    location: "VN".to_string(),
                    stamp_png_bytes: Some(stamp_png.clone()),
                },
            )
            .unwrap();

            let signed = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let (bw_u32, bh_u32, bgra) = crate::pdfium_ffi::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, signed.clone(), None)?;
                crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)
            })
            .unwrap();
            let bw = bw_u32 as usize;
            let bh = bh_u32 as usize;

            for (label, r) in [("first_sign", rect1), ("incremental_sign", rect2)] {
                let x0 = ((r.x * bw as f32).floor() as usize).min(bw - 1);
                let x1 = (((r.x + r.w) * bw as f32).ceil() as usize).min(bw);
                let y0 = ((r.y * bh as f32).floor() as usize).min(bh - 1);
                let y1 = (((r.y + r.h) * bh as f32).ceil() as usize).min(bh);

                let mut red_cnt = 0usize;
                let mut red_sx = 0.0f64;
                let mut red_sy = 0.0f64;
                let mut blue_cnt = 0usize;
                let mut blue_sx = 0.0f64;
                let mut blue_sy = 0.0f64;
                let mut min_x = usize::MAX;
                let mut max_x = 0usize;
                let mut min_y = usize::MAX;
                let mut max_y = 0usize;

                for y in y0..y1 {
                    for x in x0..x1 {
                        let off = (y * bw + x) * 4;
                        let b = bgra[off];
                        let g = bgra[off + 1];
                        let rr = bgra[off + 2];
                        if rr > 170 && g < 90 && b < 90 {
                            red_cnt += 1;
                            red_sx += x as f64;
                            red_sy += y as f64;
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                            min_y = min_y.min(y);
                            max_y = max_y.max(y);
                        } else if g > 170 && b < 90 && rr < 90 {
                            blue_cnt += 1;
                            blue_sx += x as f64;
                            blue_sy += y as f64;
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                            min_y = min_y.min(y);
                            max_y = max_y.max(y);
                        }
                    }
                }
                assert!(
                    red_cnt > 100 && blue_cnt > 100,
                    "Point 29 (rot={rot}, {label}): stamp not rendered (red={red_cnt}, blue={blue_cnt})"
                );
                let red_cx = red_sx / red_cnt as f64;
                let red_cy = red_sy / red_cnt as f64;
                let blue_cx = blue_sx / blue_cnt as f64;
                let blue_cy = blue_sy / blue_cnt as f64;
                assert!(
                    red_cy + 5.0 < blue_cy,
                    "Point 29 (rot={rot}, {label}): RED top half must be visually ABOVE BLUE bottom half (red_cy={red_cy:.1}, blue_cy={blue_cy:.1})"
                );
                assert!(
                    (red_cx - blue_cx).abs() < 4.0,
                    "Point 29 (rot={rot}, {label}): RED and BLUE must be stacked vertically, not rotated sideways (red_cx={red_cx:.1}, blue_cx={blue_cx:.1})"
                );
                // Stamp should appear in the visual LEFT half of the signature box
                let box_mid_x = (x0 + x1) as f64 * 0.5;
                assert!(
                    red_cx < box_mid_x && blue_cx < box_mid_x,
                    "Point 29 (rot={rot}, {label}): stamp must be in visual LEFT side of box (red_cx={red_cx:.1}, mid={box_mid_x:.1})"
                );
                // Stamp is 2:1 landscape -> rendered width > rendered height * 1.4
                let stamp_w = (max_x - min_x + 1) as f64;
                let stamp_h = (max_y - min_y + 1) as f64;
                assert!(
                    stamp_w > stamp_h * 1.4,
                    "Point 29 (rot={rot}, {label}): stamp aspect ratio distorted ({stamp_w}x{stamp_h})"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn test_l4_c_point30_pdf_has_signatures_doctimestamp_and_hex_escaped() {
        use crate::types::{PdfMetadataUpdate, SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        // (a) DocTimeStamp only (unlinked from AcroForm/Fields so PDFium GetSignatureCount == 0!)
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), Vec::new()));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let ts_id = doc.add_object(dictionary! {
            "Type" => "DocTimeStamp",
            "Filter" => "Adobe.PPKLite",
            "SubFilter" => "ETSI.RFC3161",
            "ByteRange" => vec![0.into(), 10.into(), 20.into(), 30.into()],
            "Contents" => Object::String(vec![0x30, 0x00], StringFormat::Hexadecimal),
        });
        let root_id = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "Extensions" => dictionary! { "TS" => ts_id },
        });
        doc.trailer.set(b"Root", root_id);
        let mut ts_pdf = Vec::new();
        doc.save_to(&mut ts_pdf).unwrap();

        assert!(
            crate::signing::pdf_has_signatures(&ts_pdf, None),
            "Point 30a: pdf_has_signatures MUST return true for DocTimeStamp-only PDF"
        );
        // Also verify metadata update preserves DocTimeStamp bytes incrementally!
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("ts_only.pdf", ts_pdf.clone()).unwrap();
        mgr.set_doc_metadata(
            &info.doc_id,
            &PdfMetadataUpdate {
                title: "After TS".into(),
                author: String::new(),
                subject: String::new(),
                keywords: String::new(),
            },
        )
        .unwrap();
        let after_meta = mgr.get_raw_bytes(&info.doc_id).unwrap();
        assert!(
            after_meta.starts_with(&ts_pdf),
            "Point 30a: set_doc_metadata on DocTimeStamp PDF must save incrementally!"
        );

        // (b) Hex-escaped PDF names `/#53ig` and `/Byte#52ange`
        let plain = build_plain_text_and_image_pdf();
        let mgr2 = DocumentManager::new();
        let info2 = mgr2.open_bytes("hex_sig.pdf", plain).unwrap();
        mgr2.sign_pdf(
            &info2.doc_id,
            &SignPdfReq {
                source: SignCertSource::SelfSigned { common_name: "Hex Esc Signer".into() },
                page_index: 0,
                rect: NormRect { x: 0.1, y: 0.8, w: 0.3, h: 0.08 },
                signer_label: "Hex Esc Signer".into(),
                reason: String::new(),
                location: String::new(),
                stamp_png_bytes: None,
            },
        )
        .unwrap();
        let mut hex_sig_pdf = mgr2.get_raw_bytes(&info2.doc_id).unwrap();
        // Replace every literal `/ByteRange` -> `/Byte#52ange` and `/Sig` -> `/#53ig` (rebuild xref via raw edit or verify lopdf parses)
        // Use a valid PDF with exact offsets via rebuilding xref after hex-escaping the name tokens:
        let raw_str = String::from_utf8_lossy(&hex_sig_pdf);
        assert!(raw_str.contains("/ByteRange") && raw_str.contains("/Sig"));
        // Build a minimal valid PDF directly with `/Type /#53ig` and `/Byte#52ange`:
        let obj1 = b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >>\nendobj\n";
        let obj2 = b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n";
        let obj3 = b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Annots [4 0 R] >>\nendobj\n";
        let obj4 = b"4 0 obj\n<< /Type /Annot /Subtype /Widget /FT /#53ig /T (S1) /V 6 0 R /P 3 0 R /Rect [10 10 100 50] >>\nendobj\n";
        let obj5 = b"5 0 obj\n<< /Fields [4 0 R] /#53igFlags 3 >>\nendobj\n";
        let obj6 = b"6 0 obj\n<< /Type /#53ig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /Byte#52ange [0 10 20 30] /Contents <3000> >>\nendobj\n";
        hex_sig_pdf.clear();
        hex_sig_pdf.extend_from_slice(b"%PDF-1.7\n");
        let mut offs = Vec::new();
        for o in [obj1.as_slice(), obj2, obj3, obj4, obj5, obj6] {
            offs.push(hex_sig_pdf.len());
            hex_sig_pdf.extend_from_slice(o);
        }
        let xref_off = hex_sig_pdf.len();
        hex_sig_pdf.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for off in offs {
            hex_sig_pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        hex_sig_pdf.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n").as_bytes(),
        );
        assert!(
            !hex_sig_pdf.windows(10).any(|w| w == b"/ByteRange")
                && !hex_sig_pdf.windows(4).any(|w| w == b"/Sig"),
            "fixture must not contain literal /ByteRange or /Sig"
        );
        assert!(
            crate::signing::pdf_has_signatures(&hex_sig_pdf, None),
            "Point 30b: pdf_has_signatures MUST detect hex-escaped /#53ig and /Byte#52ange"
        );
    }

    // =========================================================================
    // Lượt 4 — Nhóm D: Lock Hygiene for save_doc, undo, redo (points 36, 37)
    // =========================================================================

    #[test]
    fn test_l4_d_point37_undo_redo_do_not_hold_sessions_lock_across_pdfium() {
        let mgr = std::sync::Arc::new(DocumentManager::new());
        let plain = build_plain_text_and_image_pdf();
        let info = mgr.open_bytes("lock_undo.pdf", plain).unwrap();
        let doc_id = info.doc_id.clone();

        // Make one edit so undo_stack is non-empty
        mgr.rotate_pages(&doc_id, &[0], 90).unwrap();

        // (a) Hold PDFIUM_LOCK while another thread calls `undo` -> `sessions.try_lock()` MUST succeed!
        {
            let entered_pdfium = std::sync::Arc::new(std::sync::Barrier::new(2));
            let ep_bg = std::sync::Arc::clone(&entered_pdfium);
            let mgr_bg = std::sync::Arc::clone(&mgr);
            let id_bg = doc_id.clone();

            let undo_thread = std::thread::spawn(move || {
                ep_bg.wait();
                mgr_bg.undo(&id_bg)
            });

            let sessions_was_free = crate::pdfium_ffi::with_pdfium(|_| {
                entered_pdfium.wait();
                // Wait briefly so `undo_thread` enters `undo()`, snapshots (or locks), and hits PDFIUM_LOCK
                std::thread::sleep(std::time::Duration::from_millis(60));
                let free = mgr.sessions.try_lock().is_ok();
                Ok(free)
            })
            .unwrap();

            let undo_res = undo_thread.join().unwrap().unwrap();
            assert!(!undo_res.can_undo && undo_res.can_redo);
            assert!(
                sessions_was_free,
                "Point 37: undo() held self.sessions.lock() while waiting on PDFIUM_LOCK!"
            );
        }

        // (b) Hold PDFIUM_LOCK while another thread calls `redo` -> `sessions.try_lock()` MUST succeed!
        {
            let entered_pdfium = std::sync::Arc::new(std::sync::Barrier::new(2));
            let ep_bg = std::sync::Arc::clone(&entered_pdfium);
            let mgr_bg = std::sync::Arc::clone(&mgr);
            let id_bg = doc_id.clone();

            let redo_thread = std::thread::spawn(move || {
                ep_bg.wait();
                mgr_bg.redo(&id_bg)
            });

            let sessions_was_free = crate::pdfium_ffi::with_pdfium(|_| {
                entered_pdfium.wait();
                std::thread::sleep(std::time::Duration::from_millis(60));
                let free = mgr.sessions.try_lock().is_ok();
                Ok(free)
            })
            .unwrap();

            let redo_res = redo_thread.join().unwrap().unwrap();
            assert!(redo_res.can_undo && !redo_res.can_redo);
            assert!(
                sessions_was_free,
                "Point 37: redo() held self.sessions.lock() while waiting on PDFIUM_LOCK!"
            );
        }
    }

    #[test]
    fn test_l4_d_point36_save_doc_outside_sessions_lock_and_preserves_dirty() {
        let mgr = std::sync::Arc::new(DocumentManager::new());
        let plain = build_plain_text_and_image_pdf();
        // Pad with a harmless PDF comment so disk write + sync_all takes a few ms for real-save test too
        let mut big = plain;
        big.extend_from_slice(b"\n%");
        big.extend(std::iter::repeat_n(b'X', 16 * 1024 * 1024));
        big.push(b'\n');

        let info = mgr.open_bytes("lock_save.pdf", big).unwrap();
        let doc_id = info.doc_id.clone();
        mgr.rotate_pages(&doc_id, &[0], 90).unwrap();

        let pid = std::process::id();
        let out_path = std::env::temp_dir().join(format!("rustpdf_l4_d_p36_{pid}.pdf"));
        let _ = std::fs::remove_file(&out_path);

        let mgr_bg = std::sync::Arc::clone(&mgr);
        let id_bg = doc_id.clone();
        let out_s = out_path.to_string_lossy().to_string();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_bg = std::sync::Arc::clone(&done);

        let save_thread = std::thread::spawn(move || {
            let r = mgr_bg.save_doc(&id_bg, Some(&out_s));
            done_bg.store(true, std::sync::atomic::Ordering::Release);
            r
        });

        // Poll `sessions.try_lock()` while `save_doc` is writing 16 MB + sync_all to disk
        let mut blocked_count = 0usize;
        let mut free_count = 0usize;
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            if mgr.sessions.try_lock().is_ok() {
                free_count += 1;
            } else {
                blocked_count += 1;
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }

        let saved_info = save_thread.join().unwrap().unwrap();
        assert!(!saved_info.dirty);
        let _ = std::fs::remove_file(&out_path);

        assert!(
            free_count > blocked_count,
            "Point 36: save_doc held self.sessions.lock() during disk write (free={free_count}, blocked={blocked_count})"
        );

        // Deterministic concurrent-edit-during-save check:
        // If another mutation lands while `save_doc_with` is writing to disk, `sessions.lock()`
        // MUST be free during the write AND `dirty` MUST remain `true` after save returns!
        mgr.rotate_pages(&doc_id, &[0], 90).unwrap();
        assert!(mgr.get_doc_info(&doc_id).unwrap().dirty);
        let out_path2 = std::env::temp_dir().join(format!("rustpdf_l4_d_p36_conc_{pid}.pdf"));
        let info_after_conc_edit = mgr
            .save_doc_with(&doc_id, Some(out_path2.to_str().unwrap()), |path, bytes| {
                // Would deadlock if sessions.lock() were held during disk write!
                let live_info = mgr.get_doc_info(&doc_id)?;
                assert!(live_info.dirty);
                // Simulate concurrent edit arriving before disk write finishes:
                mgr.rotate_pages(&doc_id, &[0], 90)?;
                crate::atomic_write_file(path, bytes).map_err(crate::PdfError::Io)
            })
            .unwrap();
        assert!(
            info_after_conc_edit.dirty,
            "Point 36: concurrent edit during save_doc MUST keep dirty == true!"
        );
        let _ = std::fs::remove_file(&out_path2);
    }

    // =========================================================================
    // Lượt 5 — A1: Incremental signing on /Type /XRef, /ObjStm, hybrid,
    // encrypted, and RustPDF-compressed PDFs
    // =========================================================================

    #[cfg(windows)]
    #[test]
    fn test_l5_a1_incremental_sign_on_xref_stream_objstm_hybrid_encrypted_and_compressed() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{Document, SaveOptions};

        let make_req = |label: &str, y: f32| SignPdfReq {
            source: SignCertSource::SelfSigned {
                common_name: label.to_string(),
            },
            page_index: 0,
            rect: NormRect { x: 0.08, y, w: 0.32, h: 0.08 },
            signer_label: label.to_string(),
            reason: "L5 A1".to_string(),
            location: "VN".to_string(),
            stamp_png_bytes: None,
        };

        let verify_double_sign = |label: &str, input_bytes: Vec<u8>, pw: Option<&str>| {
            let mgr = DocumentManager::new();
            let info = mgr
                .open_detached_bytes(
                    input_bytes,
                    format!("{label}.pdf"),
                    None,
                    false,
                    pw.map(|s| s.to_string()),
                )
                .unwrap_or_else(|e| panic!("A1 ({label}): open failed: {e}"));
            // If already has 1 sig, just sign a 2nd time; otherwise sign twice
            let existing = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            if existing.is_empty() {
                mgr.sign_pdf(&info.doc_id, &make_req("Signer One", 0.72))
                    .unwrap_or_else(|e| panic!("A1 ({label}): 1st sign failed: {e}"));
            }
            let signed1 = mgr.get_raw_bytes(&info.doc_id).unwrap();
            mgr.sign_pdf(&info.doc_id, &make_req("Signer Two", 0.84))
                .unwrap_or_else(|e| panic!("A1 ({label}): 2nd incremental sign failed: {e}"));
            let signed2 = mgr.get_raw_bytes(&info.doc_id).unwrap();
            assert!(
                signed2.starts_with(&signed1),
                "A1 ({label}): 2nd signature must preserve signed1 verbatim"
            );
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(sigs.len(), 2, "A1 ({label}): expected 2 sigs, got {sigs:?}");
            assert!(
                sigs[0].byte_range_valid && sigs[0].crypto_valid,
                "A1 ({label}): sig1 invalid: {:?}",
                sigs[0]
            );
            assert_eq!(
                sigs[0].subsequent_changes, "subsequent_signatures",
                "A1 ({label}): sig1 subsequent_changes: {:?}",
                sigs[0]
            );
            assert!(
                sigs[1].byte_range_valid && sigs[1].crypto_valid && sigs[1].covers_whole_document,
                "A1 ({label}): sig2 invalid: {:?}",
                sigs[1]
            );
            if let Some(p) = pw {
                crate::pdfium_ffi::with_pdfium(|api| {
                    assert!(
                        crate::pdfium_ffi::OwnedDoc::from_bytes(api, signed2.clone(), None).is_err(),
                        "A1 ({label}): encrypted output lost open password"
                    );
                    let _ = crate::pdfium_ffi::OwnedDoc::from_bytes(api, signed2.clone(), Some(p))?;
                    Ok(())
                })
                .unwrap();
            }
        };

        // Helper: re-save a signed PDF using CrossReferenceStream + /ObjStm, preserving valid sig1
        // by first creating an unsigned /Type /XRef + /ObjStm PDF, signing it (wait: sign1 uses
        // lopdf::save_to which writes classic xref unless we re-sign an already XRefStream-signed PDF!).
        // Even better: build a signed PDF whose OWN sig1 ends in a `/Type /XRef` stream (exactly
        // like Adobe/VGCA/VNPT-CA/iText/PDFBox produce)!
        let build_signed_with_xref_stream = |base_plain: &[u8], pw: Option<&str>| -> Vec<u8> {
            // Take a clean PDF, save with CrossReferenceStream + ObjStm, then use IncrementalDocument
            // (which preserves CrossReferenceStream!) to append sig1, OR save via save_with_options!
            let mut d = Document::load_mem(base_plain).unwrap();
            d.version = "1.6".to_string();
            let mut xref_stm_pdf = Vec::new();
            let opts = SaveOptions::builder()
                .use_object_streams(true)
                .use_xref_streams(true)
                .build();
            d.save_with_options(&mut xref_stm_pdf, opts.clone()).unwrap();
            assert!(
                xref_stm_pdf.windows(10).any(|w| w == b"/Type/XRef" || w == b"/Type /XRef")
                    || xref_stm_pdf.windows(5).any(|w| w == b"/XRef"),
                "fixture must use CrossReferenceStream"
            );
            let input = if let Some(p) = pw {
                let enc_classic = crate::security::encrypt_pdf_bytes(&xref_stm_pdf, p, p).unwrap();
                let mut ed = crate::security::load_lopdf_decrypted(&enc_classic, p).unwrap();
                let state = ed.encryption_state.take().unwrap();
                ed.version = "1.6".to_string();
                ed.encrypt(&state).unwrap();
                let mut out = Vec::new();
                ed.save_with_options(&mut out, opts).unwrap();
                out
            } else {
                xref_stm_pdf
            };
            // Sign incrementally right onto the CrossReferenceStream PDF (so the signed PDF ITSELF
            // uses CrossReferenceStream!)
            crate::pdfium_ffi::with_pdfium(|api| {
                crate::signing::sign_pdf_bytes_incremental(
                    api,
                    &input,
                    &make_req("XRefStream Signer 1", 0.72),
                    pw,
                )
            })
            .expect("A1: incremental signing directly onto /Type /XRef + /ObjStm PDF must succeed")
        };

        let plain = build_plain_text_and_image_pdf();

        // (1) PDF with /Type /XRef + /ObjStm (signed once via XRefStream, then signed a 2nd time!)
        let xref_signed1 = build_signed_with_xref_stream(&plain, None);
        verify_double_sign("xref_stream_objstm", xref_signed1, None);

        // (2) Encrypted PDF with /Type /XRef + /ObjStm
        let enc_xref_signed1 = build_signed_with_xref_stream(&plain, Some("a1pw123"));
        verify_double_sign("enc_xref_stream_objstm", enc_xref_signed1, Some("a1pw123"));

        // (3) Hybrid-reference PDF (classic xref table + /XRefStm pointing to a /Type /XRef stream)
        {
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("hybrid_base.pdf", plain.clone()).unwrap();
            mgr.sign_pdf(&info.doc_id, &make_req("Hybrid Base Signer", 0.60)).unwrap();
            let base_signed = mgr.get_raw_bytes(&info.doc_id).unwrap();
            // Append an incremental update formatted as a hybrid-reference section: classic xref
            // table + trailer containing `/XRefStm <offset>` pointing to a `/Type /XRef` stream.
            let prev = Document::load_mem(&base_signed).unwrap();
            let root_ref = prev.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let max_id = prev.max_id;
            let stm_id = max_id + 1;
            let mut hybrid = base_signed.clone();
            if !hybrid.ends_with(b"\n") {
                hybrid.push(b'\n');
            }
            let xref_stm_off = hybrid.len();
            // Minimal valid 0-entry /Type /XRef stream object
            let stm_obj = format!(
                "{stm_id} 0 obj\n<< /Type /XRef /Size {} /W [1 2 1] /Index [0 0] /Root {} {} R /Length 0 >>\nstream\n\nendstream\nendobj\n",
                stm_id + 1,
                root_ref.0,
                root_ref.1
            );
            hybrid.extend_from_slice(stm_obj.as_bytes());
            let classic_xref_off = hybrid.len();
            let classic_trailer = format!(
                "xref\n0 1\n0000000000 65535 f \n{stm_id} 1\n{xref_stm_off:010} 00000 n \ntrailer\n<< /Size {} /Root {} {} R /Prev {} /XRefStm {} >>\nstartxref\n{classic_xref_off}\n%%EOF\n",
                stm_id + 1,
                root_ref.0,
                root_ref.1,
                prev.xref_start,
                xref_stm_off
            );
            hybrid.extend_from_slice(classic_trailer.as_bytes());
            verify_double_sign("hybrid_xref", hybrid, None);
        }

        // (4) PDF compressed by RustPDF itself (which enables /Type /XRef + /ObjStm), then signed twice!
        {
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("to_compress.pdf", plain.clone()).unwrap();
            let _ = mgr.compress_pdf(&info.doc_id, crate::CompressPreset::Balanced).unwrap();
            let compressed = mgr.get_raw_bytes(&info.doc_id).unwrap();
            // Also verify direct incremental signing on the compressed PDF right away!
            let compressed_inc_sig1 = crate::pdfium_ffi::with_pdfium(|api| {
                crate::signing::sign_pdf_bytes_incremental(
                    api,
                    &compressed,
                    &make_req("Compressed Signer 1", 0.72),
                    None,
                )
            })
            .expect("A1: incremental sign on RustPDF-compressed PDF must succeed");
            verify_double_sign("rustpdf_compressed", compressed_inc_sig1, None);
        }
    }

    // =========================================================================
    // Lượt 5 — A2: Hierarchical AcroForm redaction preserves sibling fields
    // =========================================================================

    #[test]
    fn test_l5_a2_hierarchical_acroform_preserves_sibling_fields() {
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let c1 = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 12 Tf 72 780 Td (Customer Form) Tj ET\n".to_vec(),
        ));
        let p1 = doc.new_object_id();

        let group_id = doc.new_object_id();
        let root_group_id = doc.new_object_id();
        let sub_only_group_id = doc.new_object_id();

        // Sibling fields under /T (KhachHang), each with its OWN /T and /V:
        let hoten_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "Parent" => group_id,
            "T" => Object::String(b"HoTen".to_vec(), StringFormat::Literal),
            "V" => Object::String(b"Nguyen Van A".to_vec(), StringFormat::Literal),
            "P" => p1,
            "Rect" => vec![72.into(), 700.into(), 260.into(), 724.into()],
        });
        let diachi_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "Parent" => group_id,
            "T" => Object::String(b"DiaChi".to_vec(), StringFormat::Literal),
            "V" => Object::String(b"Ha Noi".to_vec(), StringFormat::Literal),
            "P" => p1,
            "Rect" => vec![72.into(), 650.into(), 260.into(), 674.into()],
        });
        let sdt_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "Parent" => group_id,
            "T" => Object::String(b"SoDienThoai".to_vec(), StringFormat::Literal),
            "V" => Object::String(b"0901234567".to_vec(), StringFormat::Literal),
            "P" => p1,
            "Rect" => vec![72.into(), 600.into(), 260.into(), 624.into()],
        });
        doc.objects.insert(
            group_id,
            Object::Dictionary(dictionary! {
                "T" => Object::String(b"KhachHang".to_vec(), StringFormat::Literal),
                "Parent" => root_group_id,
                "Kids" => vec![hoten_id.into(), diachi_id.into(), sdt_id.into()],
            }),
        );

        // Second sub-group with a single child field that becomes empty upon redaction;
        // detaching it from root_group_id must NOT wipe sibling group `KhachHang`!
        let temp_secret_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "Parent" => sub_only_group_id,
            "T" => Object::String(b"MaPin".to_vec(), StringFormat::Literal),
            "V" => Object::String(b"999888".to_vec(), StringFormat::Literal),
            "P" => p1,
            "Rect" => vec![72.into(), 540.into(), 260.into(), 564.into()],
        });
        doc.objects.insert(
            sub_only_group_id,
            Object::Dictionary(dictionary! {
                "T" => Object::String(b"BaoMat".to_vec(), StringFormat::Literal),
                "Parent" => root_group_id,
                "Kids" => vec![temp_secret_id.into()],
            }),
        );
        doc.objects.insert(
            root_group_id,
            Object::Dictionary(dictionary! {
                "T" => Object::String(b"HoSo".to_vec(), StringFormat::Literal),
                "Kids" => vec![group_id.into(), sub_only_group_id.into()],
            }),
        );

        doc.objects.insert(
            p1,
            Object::Dictionary(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                "Contents" => c1,
                "Annots" => vec![hoten_id.into(), diachi_id.into(), sdt_id.into(), temp_secret_id.into()],
            }),
        );
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }),
        );
        let acro_id = doc.add_object(dictionary! { "Fields" => vec![root_group_id.into()] });
        let root_id = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro_id,
        });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("hier_form.pdf", pdf).unwrap();
        // Redact ONLY `SoDienThoai` (y=600..624) and `MaPin` (y=540..564); leave `HoTen` & `DiaChi` untouched!
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[
                NormRect {
                    x: 65.0 / 595.0,
                    y: (842.0 - 630.0) / 842.0,
                    w: 210.0 / 595.0,
                    h: 36.0 / 842.0,
                },
                NormRect {
                    x: 65.0 / 595.0,
                    y: (842.0 - 570.0) / 842.0,
                    w: 210.0 / 595.0,
                    h: 36.0 / 842.0,
                },
            ],
            [0, 0, 0, 255],
        )
        .unwrap();

        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let out_str = String::from_utf8_lossy(&out);
        assert!(!out_str.contains("0901234567"), "redacted SoDienThoai leaked!");
        assert!(!out_str.contains("999888"), "redacted MaPin leaked!");

        let lo = Document::load_mem(&out).unwrap();
        let mut found_hoten = false;
        let mut found_diachi = false;
        let mut found_baomat = false;
        for obj in lo.objects.values() {
            if let Ok(d) = obj.as_dict() {
                let t = d.get(b"T").ok().and_then(|o| o.as_str().ok());
                let v = d.get(b"V").ok().and_then(|o| o.as_str().ok());
                if t == Some(b"HoTen") {
                    assert_eq!(
                        v,
                        Some(b"Nguyen Van A".as_slice()),
                        "A2: sibling field HoTen value was wiped!"
                    );
                    found_hoten = true;
                }
                if t == Some(b"DiaChi") {
                    assert_eq!(
                        v,
                        Some(b"Ha Noi".as_slice()),
                        "A2: sibling field DiaChi value was wiped!"
                    );
                    found_diachi = true;
                }
                if t == Some(b"BaoMat") {
                    found_baomat = true;
                }
            }
        }
        assert!(found_hoten && found_diachi, "A2: sibling fields HoTen/DiaChi missing!");
        assert!(!found_baomat, "A2: empty parent group BaoMat should have been pruned!");
    }

    // =========================================================================
    // Lượt 5 — A3: Resource scanning (Type 3, gs/SMask, Annot AP) & no false
    // reject when an unrelated Form stream is unreadable
    // =========================================================================

    #[test]
    fn test_l5_a3_preserve_type3_smask_ap_resources_and_no_false_reject_on_unreadable_form() {
        use lopdf::{dictionary, Document, Object, Stream};

        let make_1px_img = |val: u8| -> Object {
            Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 2i64, "Height" => 2i64,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
                },
                vec![val; 4],
            ))
        };

        // (1) Type 3 font + gs/SMask + surviving Annot /AP inheriting page /Resources:
        // Test /Pattern & /Shading end-to-end through full `apply_redactions` AND /XObject via
        // `strip_post_redaction_artifacts` (since PDFium's own GenerateContent only leaves
        // /Pattern & /Shading untouched on single-page resources while inherited/unregenerated
        // resources keep /XObject too).
        {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let helv_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let im_t3 = doc.add_object(make_1px_img(0xA1));
            let im_sm = doc.add_object(make_1px_img(0xB2));
            let im_ap = doc.add_object(make_1px_img(0xC3));
            let make_pat = || {
                Stream::new(
                    dictionary! {
                        "Type" => "Pattern", "PatternType" => 1i64,
                        "PaintType" => 1i64, "TilingType" => 1i64,
                        "BBox" => vec![0.into(), 0.into(), 8.into(), 8.into()],
                        "XStep" => 8i64, "YStep" => 8i64,
                        "Resources" => lopdf::Dictionary::new(),
                    },
                    b"0 1 0 rg 0 0 4 4 re f\n".to_vec(),
                )
            };
            let fn_id = doc.add_object(dictionary! {
                "FunctionType" => 2i64, "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![1.into(), 0.into(), 0.into()],
                "C1" => vec![0.into(), 0.into(), 1.into()],
                "N" => 1i64,
            });
            let make_sh = || {
                dictionary! {
                    "ShadingType" => 2i64, "ColorSpace" => "DeviceRGB",
                    "Coords" => vec![0.into(), 0.into(), 50.into(), 50.into()],
                    "Function" => fn_id,
                }
            };
            let pat_t3 = doc.add_object(make_pat());
            let pat_sm = doc.add_object(make_pat());
            let pat_ap = doc.add_object(make_pat());
            let sh_t3 = doc.add_object(make_sh());
            let sh_sm = doc.add_object(make_sh());
            let sh_ap = doc.add_object(make_sh());

            let charproc_a = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"1000 0 d0 q 100 0 0 100 0 0 cm /ImT3 Do /Pattern cs /PatT3 scn /ShT3 sh Q\n".to_vec(),
            ));
            let t3_font = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type3",
                "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
                "FontMatrix" => vec![Object::Real(0.001), 0.into(), 0.into(), Object::Real(0.001), 0.into(), 0.into()],
                "CharProcs" => dictionary! { "a" => charproc_a },
                "Encoding" => dictionary! {
                    "Type" => "Encoding",
                    "Differences" => vec![97i64.into(), Object::Name(b"a".to_vec())],
                },
                "FirstChar" => 97i64, "LastChar" => 97i64,
                "Widths" => vec![1000i64.into()],
            });
            let smask_form = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
                    "Group" => dictionary! { "Type" => "Group", "S" => "Transparency", "CS" => "DeviceGray" },
                },
                b"q 50 0 0 50 0 0 cm /ImSM Do /Pattern cs /PatSM scn /ShSM sh Q\n".to_vec(),
            ));
            let gs_id = doc.add_object(dictionary! {
                "Type" => "ExtGState",
                "SMask" => dictionary! { "Type" => "Mask", "S" => "Luminosity", "G" => smask_form },
            });
            let ap_form = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 60.into(), 30.into()],
                },
                b"q 60 0 0 30 0 0 cm /ImAP Do /Pattern cs /PatAP scn /ShAP sh Q\n".to_vec(),
            ));
            let p1 = doc.new_object_id();
            let keep_annot = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Stamp",
                "Rect" => vec![400.into(), 100.into(), 460.into(), 130.into()],
                "P" => p1,
                "AP" => dictionary! { "N" => ap_form },
            });
            let res_id = doc.add_object(dictionary! {
                "Font" => dictionary! { "F1" => helv_id, "FT3" => t3_font },
                "ExtGState" => dictionary! { "GS1" => gs_id },
                "XObject" => dictionary! { "ImT3" => im_t3, "ImSM" => im_sm, "ImAP" => im_ap },
                "Pattern" => dictionary! { "PatT3" => pat_t3, "PatSM" => pat_sm, "PatAP" => pat_ap },
                "Shading" => dictionary! { "ShT3" => sh_t3, "ShSM" => sh_sm, "ShAP" => sh_ap },
            });
            let c_keep = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q /GS1 gs 100 200 80 80 re f Q\nBT /FT3 20 Tf 72 300 Td (a) Tj ET\n".to_vec(),
            ));
            let c_redact = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"BT /F1 14 Tf 72 720 Td (REDACT_ME_A3) Tj ET\n".to_vec(),
            ));
            doc.objects.insert(
                p1,
                Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Resources" => res_id, "Contents" => vec![c_keep.into(), c_redact.into()],
                    "Annots" => vec![keep_annot.into()],
                }),
            );
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root_id);
            let mut pdf = Vec::new();
            doc.save_to(&mut pdf).unwrap();

            // (1a) Direct `strip_post_redaction_artifacts` preserves /XObject, /Pattern, /Shading
            // across Type 3, gs/SMask, and surviving Annot /AP
            let post_dummy = crate::redact::RedactionPostInfo {
                touched_mcids: std::collections::HashSet::new(),
                touched_inline_texts: std::collections::HashSet::new(),
                removed_pattern_suspect: true,
                removed_shading: true,
                scrubbed_or_removed_image: true,
                has_overlapping_annots: false,
                pdf_boxes: vec![[60.0, 705.0, 280.0, 745.0]],
                redacted_only_image_raw_streams: Vec::new(),
            };
            let (stripped_direct, _) =
                crate::redact::strip_post_redaction_artifacts(&pdf, 0, &post_dummy).unwrap();
            let lo_direct = Document::load_mem(&stripped_direct).unwrap();
            let pid_d = *lo_direct.get_pages().get(&1).unwrap();
            let xobjs_d = crate::compress::collect_page_xobjects(&lo_direct, pid_d);
            assert!(xobjs_d.contains_key(b"ImT3".as_slice()), "A3: Type 3 XObject ImT3 was pruned!");
            assert!(xobjs_d.contains_key(b"ImSM".as_slice()), "A3: ExtGState SMask XObject ImSM was pruned!");
            assert!(xobjs_d.contains_key(b"ImAP".as_slice()), "A3: Annot AP XObject ImAP was pruned!");

            // (1b) End-to-end `apply_redactions` preserves Pattern & Shading across Type 3, gs/SMask & Annot /AP
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a3_resources.pdf", pdf).unwrap();
            mgr.apply_redactions(
                &info.doc_id,
                0,
                &[NormRect {
                    x: 60.0 / 595.0,
                    y: (842.0 - 745.0) / 842.0,
                    w: 220.0 / 595.0,
                    h: 40.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let lo = Document::load_mem(&out).unwrap();
            let pid = *lo.get_pages().get(&1).unwrap();
            let eff_res = crate::compress::effective_page_resources(&lo, pid).unwrap();
            let pats = eff_res.get(b"Pattern").unwrap().as_dict().unwrap();
            let shs = eff_res.get(b"Shading").unwrap().as_dict().unwrap();
            for k in [b"PatT3".as_slice(), b"PatSM", b"PatAP"] {
                assert!(pats.has(k), "A3: Pattern {} was wrongly pruned!", String::from_utf8_lossy(k));
            }
            for k in [b"ShT3".as_slice(), b"ShSM", b"ShAP"] {
                assert!(shs.has(k), "A3: Shading {} was wrongly pruned!", String::from_utf8_lossy(k));
            }
        }

        // (2) Unrelated Form without /Resources using filter lopdf cannot decode + unrelated Pattern:
        // redacting text elsewhere on the page MUST NOT fail with false error!
        {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let helv_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            // Unreadable Form XObject (custom/unknown filter) placed safely at bottom of page
            let bad_form = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 50.into(), 50.into()],
                    "Filter" => "JBIG2Decode",
                },
                vec![0xDE, 0xAD, 0xBE, 0xEF],
            ));
            let safe_pat = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "Pattern", "PatternType" => 1i64,
                    "PaintType" => 1i64, "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                    "XStep" => 10i64, "YStep" => 10i64,
                    "Resources" => lopdf::Dictionary::new(),
                },
                b"0 0 1 rg 0 0 5 5 re f\n".to_vec(),
            ));
            let res_id = doc.add_object(dictionary! {
                "Font" => dictionary! { "F1" => helv_id },
                "XObject" => dictionary! { "FmOdd" => bad_form },
                "Pattern" => dictionary! { "P1" => safe_pat },
            });
            let content = b"BT /F1 14 Tf 72 720 Td (REDACT_ME_A3_2) Tj ET\n\
                q 1 0 0 1 400 100 cm /FmOdd Do Q\n\
                q /Pattern cs /P1 scn 50 100 40 40 re f Q\n".to_vec();
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), content));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => res_id, "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root_id);
            let mut pdf = Vec::new();
            doc.save_to(&mut pdf).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a3_unreadable_form.pdf", pdf).unwrap();
            mgr.apply_redactions(
                &info.doc_id,
                0,
                &[NormRect {
                    x: 60.0 / 595.0,
                    y: (842.0 - 745.0) / 842.0,
                    w: 220.0 / 595.0,
                    h: 40.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .expect("A3: unrelated undecodable Form outside redaction box must NOT reject redaction!");
            let txt = mgr.extract_page_text(&info.doc_id, 0).unwrap();
            assert!(!txt.contains("REDACT_ME_A3_2"));
        }
    }

    // =========================================================================
    // Lượt 5 — A4: Clipped image redaction preserves clip path, scrubs hidden
    // pixels inside redaction box, and isolates shared images across pages
    // =========================================================================

    #[test]
    fn test_l5_a4_clipped_image_redaction_preserves_clip_and_scrubs_hidden_under_box() {
        use lopdf::{dictionary, Document, Object, Stream};

        // 200x200 RGB image placed at PDF [100, 200, 300, 400] (1 px = 1 pt):
        // - Image x in [0..50]  (PDF x 100..150): MAGENTA (240, 20, 240) — hidden by clip!
        // - Image x in [50..125] (PDF x 150..225): RED (240, 20, 20) — visible inside clip
        // - Image x in [125..200] (PDF x 225..300): GREEN (20, 220, 20) — visible inside clip
        let iw = 200usize;
        let ih = 200usize;
        let mut rgb = vec![0u8; iw * ih * 3];
        for y in 0..ih {
            for x in 0..iw {
                let o = (y * iw + x) * 3;
                if x < 50 {
                    rgb[o] = 240;
                    rgb[o + 1] = 20;
                    rgb[o + 2] = 240; // MAGENTA (hidden outside clip x<150)
                } else if x < 125 {
                    rgb[o] = 240;
                    rgb[o + 1] = 20;
                    rgb[o + 2] = 20; // RED
                } else {
                    rgb[o] = 20;
                    rgb[o + 1] = 220;
                    rgb[o + 2] = 20; // GREEN
                }
            }
        }

        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let img_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => iw as i64, "Height" => ih as i64,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
            },
            rgb,
        )));
        let res_id = doc.add_object(dictionary! {
            "XObject" => dictionary! { "ImClip" => img_id },
        });
        // Clip strictly to [150..280, 220..380] so PDF x in [100..150] (MAGENTA) is completely hidden!
        let content = b"q 150 220 130 160 re W n 200 0 0 200 100 200 cm /ImClip Do Q\n".to_vec();
        let c1 = doc.add_object(Stream::new(lopdf::Dictionary::new(), content.clone()));
        let c2 = doc.add_object(Stream::new(lopdf::Dictionary::new(), content));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id, "Contents" => c1,
        });
        // Page 2 shares the EXACT same Image XObject `img_id` (and shared `/Resources`!)
        let p2 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id, "Contents" => c2,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();

        // Render Page 1 & Page 2 BEFORE redaction
        let (bw_before, bh_before, p1_before, p2_before) = crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, pdf.clone(), None)?;
            let (w1, h1, b1) = crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)?;
            let (_, _, b2) = crate::render::render_page_bgra(api, &d, 1, 1.0, 2048)?;
            Ok((w1 as usize, h1 as usize, b1, b2))
        })
        .unwrap();
        // Sanity check: BEFORE redaction, NO magenta pixel is visible on screen (clipped away!)
        let count_magenta = |bgra: &[u8], bw: usize, bh: usize, x0: usize, x1: usize, y0: usize, y1: usize| {
            let mut cnt = 0usize;
            for y in y0.min(bh)..y1.min(bh) {
                for x in x0.min(bw)..x1.min(bw) {
                    let o = (y * bw + x) * 4;
                    let (b, g, r) = (bgra[o], bgra[o + 1], bgra[o + 2]);
                    if r > 180 && b > 180 && g < 80 {
                        cnt += 1;
                    }
                }
            }
            cnt
        };
        assert_eq!(count_magenta(&p1_before, bw_before, bh_before, 100, 148, 442, 642), 0);

        // Redact box covering PDF [120..200, 310..370]: overlaps BOTH hidden MAGENTA [120..150] AND visible RED [150..200]
        // Leaves hidden MAGENTA at PDF [100..150, 220..290] OUTSIDE the redaction box!
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("clipped_img.pdf", pdf).unwrap();
        mgr.apply_redactions(
            &info.doc_id,
            0,
            &[NormRect {
                x: 120.0 / 595.0,
                y: (842.0 - 370.0) / 842.0,
                w: 80.0 / 595.0,
                h: 60.0 / 842.0,
            }],
            [0, 0, 0, 255],
        )
        .unwrap();

        let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let (bw_after, bh_after, p1_after, p2_after) = crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out.clone(), None)?;
            let (w1, h1, b1) = crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)?;
            let (_, _, b2) = crate::render::render_page_bgra(api, &d, 1, 1.0, 2048)?;
            Ok((w1 as usize, h1 as usize, b1, b2))
        })
        .unwrap();

        // (a) Clip path preserved on Page 1: previously-hidden MAGENTA outside redaction box MUST STILL BE HIDDEN!
        // PDF y [220..290] -> screen y [842-290 .. 842-220] = [552..622], PDF x [102..146]
        let leaked_magenta = count_magenta(&p1_after, bw_after, bh_after, 102, 146, 552, 622);
        assert_eq!(
            leaked_magenta, 0,
            "A4: clip path was lost — {leaked_magenta} previously-clipped MAGENTA pixels leaked onto the page!"
        );

        // (b) Page 2 (which shared `/ImClip`!) must remain 100% pixel-identical to before!
        assert_eq!(
            p2_after, p2_before,
            "A4: redacting shared clipped image on Page 1 corrupted Page 2!"
        );

        // (c) Underlying image stream on Page 1 must have SCRUBBED the hidden MAGENTA inside the redaction box
        // PDF [120..150, 310..370] -> image px x in [20..50], image row y in [30..90] (since PDF y=400 is row 0)!
        let lo = Document::load_mem(&out).unwrap();
        let pid1 = *lo.get_pages().get(&1).unwrap();
        let xobjs1 = crate::compress::collect_page_xobjects(&lo, pid1);
        assert!(!xobjs1.is_empty(), "A4: page 1 image XObject missing");
        let mut checked_p1_img = false;
        for &xid in xobjs1.values() {
            if let Ok(Object::Stream(s)) = lo.get_object(xid) {
                if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image".as_slice()) {
                    let w = s.dict.get(b"Width").unwrap().as_i64().unwrap() as usize;
                    let h = s.dict.get(b"Height").unwrap().as_i64().unwrap() as usize;
                    let raw = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                    // Check center of hidden-under-redaction-box region (img x=35/200, row y=60/200)
                    let sx = (35 * w) / 200;
                    let sy = (60 * h) / 200;
                    let bpp = raw.len() / (w * h);
                    assert!(bpp >= 3, "expected RGB/RGBA stream, bpp={bpp}");
                    let o = (sy * w + sx) * bpp;
                    let (r, g, b) = (raw[o], raw[o + 1], raw[o + 2]);
                    assert!(
                        r < 30 && g < 30 && b < 30,
                        "A4: hidden pixel inside redaction box (x={sx}, y={sy}) was NOT scrubbed! got RGB=({r},{g},{b})"
                    );
                    checked_p1_img = true;
                }
            }
        }
        assert!(checked_p1_img, "A4: failed to inspect page 1 scrubbed image stream");

        // (d) Clipped image with /SMask (fmt=4, so GetBitmap is used directly) + translucent ExtGState (/ca 0.35):
        // Old `FPDFPageObj_NewImageObj` dropped BOTH the clip path (exposing hidden MAGENTA!) AND `/ca 0.35` opacity!
        {
            let mut doc2 = Document::with_version("1.7");
            let pages_id = doc2.new_object_id();
            let mut rgb2 = vec![0u8; iw * ih * 3];
            for y in 0..ih {
                for x in 0..iw {
                    let o = (y * iw + x) * 3;
                    if x < 50 {
                        rgb2[o] = 240; rgb2[o + 1] = 20; rgb2[o + 2] = 240; // hidden MAGENTA
                    } else {
                        rgb2[o] = 20; rgb2[o + 1] = 20; rgb2[o + 2] = 240; // visible BLUE
                    }
                }
            }
            let smask_id = doc2.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => iw as i64, "Height" => ih as i64,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
                },
                vec![250u8; iw * ih],
            )));
            let img2 = doc2.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => iw as i64, "Height" => ih as i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                    "SMask" => smask_id,
                },
                rgb2,
            )));
            let gs_alpha = doc2.add_object(dictionary! {
                "Type" => "ExtGState",
                "ca" => Object::Real(0.35),
                "CA" => Object::Real(0.35),
            });
            let res2 = doc2.add_object(dictionary! {
                "XObject" => dictionary! { "ImA" => img2 },
                "ExtGState" => dictionary! { "GSA" => gs_alpha },
            });
            // Clipped to [150..280, 220..380] with 35% opacity!
            let c = b"q /GSA gs 150 220 130 160 re W n 200 0 0 200 100 200 cm /ImA Do Q\n".to_vec();
            let c_id = doc2.add_object(Stream::new(lopdf::Dictionary::new(), c));
            let p = doc2.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => res2, "Contents" => c_id,
            });
            doc2.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1,
            }));
            let root2 = doc2.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc2.trailer.set(b"Root", root2);
            let mut pdf2 = Vec::new();
            doc2.save_to(&mut pdf2).unwrap();

            let (bw2, bh2, before2) = crate::pdfium_ffi::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, pdf2.clone(), None)?;
                let (w, h, b) = crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)?;
                Ok((w as usize, h as usize, b))
            })
            .unwrap();
            // Sample intact translucent BLUE pixel at PDF (240, 260) -> screen (240, 842-260=582)
            let px_before_r = before2[(582 * bw2 + 240) * 4 + 2];
            assert!(
                px_before_r > 140,
                "fixture sanity: 35% blue over white should have R > 140, got {px_before_r}"
            );

            let mgr2 = DocumentManager::new();
            let info2 = mgr2.open_bytes("clipped_alpha.pdf", pdf2).unwrap();
            mgr2.apply_redactions(
                &info2.doc_id,
                0,
                &[NormRect {
                    x: 120.0 / 595.0,
                    y: (842.0 - 370.0) / 842.0,
                    w: 80.0 / 595.0,
                    h: 60.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let out2 = mgr2.get_raw_bytes(&info2.doc_id).unwrap();
            let (bw2a, bh2a, after2) = crate::pdfium_ffi::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out2.clone(), None)?;
                let (w, h, b) = crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)?;
                Ok((w as usize, h as usize, b))
            })
            .unwrap();

            // Clip path must remain intact (no MAGENTA at PDF x 102..146, y 220..290 -> screen y 552..622)
            let mut non_white_outside_clip = 0usize;
            for y in 552..622.min(bh2a) {
                for x in 102..146.min(bw2a) {
                    let o = (y * bw2a + x) * 4;
                    if after2[o] < 245 || after2[o + 1] < 245 || after2[o + 2] < 245 {
                        non_white_outside_clip += 1;
                    }
                }
            }
            assert_eq!(
                non_white_outside_clip, 0,
                "A4: clip path lost on SMask+alpha image — {non_white_outside_clip} hidden pixels leaked!"
            );

            // Translucent opacity (/ca 0.35) must remain intact on the unredacted part of the image!
            let px_after_r = after2[(582 * bw2a + 240) * 4 + 2];
            assert!(
                (px_after_r as i32 - px_before_r as i32).abs() <= 10,
                "A4: ExtGState opacity /ca 0.35 was lost (R before={px_before_r}, after={px_after_r})!"
            );
            let _ = bh2;
        }

        // (e) Clipped DeviceGray image (fmt=1) + /BM /Multiply blend mode over a yellow backdrop:
        // Old `FPDFPageObj_NewImageObj` dropped the clip path completely (exposing clipped dark strip)
        // AND dropped `/BM /Multiply` (making the image opaque gray instead of multiplying onto yellow)!
        {
            let mut doc3 = Document::with_version("1.7");
            let pages_id = doc3.new_object_id();
            let mut gray = vec![200u8; iw * ih]; // light gray (200)
            for y in 0..ih {
                for x in 0..50 {
                    gray[y * iw + x] = 20; // DARK strip in x<50 — hidden by clip!
                }
            }
            let img3 = doc3.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => iw as i64, "Height" => ih as i64,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
                },
                gray,
            )));
            let gs_mul = doc3.add_object(dictionary! {
                "Type" => "ExtGState",
                "BM" => "Multiply",
            });
            let res3 = doc3.add_object(dictionary! {
                "XObject" => dictionary! { "ImG" => img3 },
                "ExtGState" => dictionary! { "GSM" => gs_mul },
            });
            // Yellow backdrop strictly outside the redaction box [120..200, 310..370] and inside clip [150..280, 220..380]
            let c = b"q 1 1 0 rg 220 235 45 50 re f Q\n\
                      q /GSM gs 150 220 130 160 re W n 200 0 0 200 100 200 cm /ImG Do Q\n"
                .to_vec();
            let c_id = doc3.add_object(Stream::new(lopdf::Dictionary::new(), c));
            let p = doc3.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => res3, "Contents" => c_id,
            });
            doc3.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1,
            }));
            let root3 = doc3.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc3.trailer.set(b"Root", root3);
            let mut pdf3 = Vec::new();
            doc3.save_to(&mut pdf3).unwrap();

            let (bw3_b, _, before3) = crate::pdfium_ffi::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, pdf3.clone(), None)?;
                let (w, h, b) = crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)?;
                Ok((w as usize, h as usize, b))
            })
            .unwrap();
            let ob_mul = (582 * bw3_b + 240) * 4;
            let before_mul = (before3[ob_mul + 2], before3[ob_mul + 1], before3[ob_mul]);

            let mgr3 = DocumentManager::new();
            let info3 = mgr3.open_bytes("clipped_gray_mul.pdf", pdf3).unwrap();
            mgr3.apply_redactions(
                &info3.doc_id,
                0,
                &[NormRect {
                    x: 120.0 / 595.0,
                    y: (842.0 - 370.0) / 842.0,
                    w: 80.0 / 595.0,
                    h: 60.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let out3 = mgr3.get_raw_bytes(&info3.doc_id).unwrap();
            let (bw3, bh3, after3) = crate::pdfium_ffi::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out3.clone(), None)?;
                let (w, h, b) = crate::render::render_page_bgra(api, &d, 0, 1.0, 2048)?;
                Ok((w as usize, h as usize, b))
            })
            .unwrap();

            // Outside clip [102..146, y 220..290 -> screen y 552..622] MUST remain pure WHITE (not dark gray 20!)
            let mut dark_leaks = 0usize;
            for y in 552..622.min(bh3) {
                for x in 102..146.min(bw3) {
                    let o = (y * bw3 + x) * 4;
                    if after3[o] < 245 || after3[o + 1] < 245 || after3[o + 2] < 245 {
                        dark_leaks += 1;
                    }
                }
            }
            assert_eq!(
                dark_leaks, 0,
                "A4: clip path lost on DeviceGray image — {dark_leaks} hidden dark pixels leaked!"
            );

            // Inside clip on intact region PDF (240, 260) -> screen (240, 582): Multiply(yellow=(255,255,0), gray=200)
            // MUST remain yellowish (R>170, G>170, B<30), NOT neutral gray (B~200)!
            let o_mul = (582 * bw3 + 240) * 4;
            let (mb, mg, mr) = (after3[o_mul], after3[o_mul + 1], after3[o_mul + 2]);
            let lo3 = Document::load_mem(&out3).unwrap();
            let p3 = *lo3.get_pages().get(&1).unwrap();
            let c3 = lo3.get_page_content(p3);
            let r3 = crate::compress::effective_page_resources(&lo3, p3);
            assert!(
                mr > 170 && mg > 170 && mb < 30,
                "A4: /BM /Multiply blend mode lost! before={before_mul:?}, after=({mr},{mg},{mb}), content={}, res={r3:?}",
                String::from_utf8_lossy(&c3)
            );
        }
    }

    // =========================================================================
    // Lượt 5 — A5: Per-doc save serialization & save_doc_variant revision check
    // =========================================================================

    #[test]
    fn test_l5_a5_concurrent_saves_serialized_no_stale_overwrite_and_last_path_wins() {
        let mgr = std::sync::Arc::new(DocumentManager::new());
        let plain = build_plain_text_and_image_pdf();
        let info = mgr.open_bytes("a5_race.pdf", plain).unwrap();
        let doc_id = info.doc_id.clone();

        // Make rev 2
        mgr.rotate_pages(&doc_id, &[0], 90).unwrap();
        let rev2_bytes = mgr.get_raw_bytes(&doc_id).unwrap();

        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("rustpdf_l5_a5_{pid}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path_main = root.join("doc.pdf");
        let path_p1 = root.join("p1.pdf");
        let path_p2 = root.join("p2.pdf");

        // (1) Save 1 (slow) starts on rev 2; while it is in flight, doc is edited to rev 3 and
        // Save 2 is invoked on the SAME path. After both finish, disk MUST hold rev 3 (never
        // overwritten by stale rev 2!) and `dirty` must match disk state.
        {
            let (tx_entered, rx_entered) = std::sync::mpsc::channel::<()>();
            let (tx_release, rx_release) = std::sync::mpsc::channel::<()>();

            let mgr1 = std::sync::Arc::clone(&mgr);
            let id1 = doc_id.clone();
            let pm1 = path_main.to_string_lossy().to_string();
            let h1 = std::thread::spawn(move || {
                mgr1.save_doc_with(&id1, Some(&pm1), |p, b| {
                    let _ = tx_entered.send(());
                    let _ = rx_release.recv();
                    crate::atomic_write_file(p, b).map_err(crate::PdfError::Io)
                })
            });

            rx_entered.recv().unwrap();
            // Edit document to rev 3 while Save 1 is in flight!
            mgr.rotate_pages(&doc_id, &[0], 90).unwrap();
            let rev3_bytes = mgr.get_raw_bytes(&doc_id).unwrap();
            assert_ne!(rev3_bytes, rev2_bytes);

            // Launch Save 2 (same path) on thread 2; give it 40ms to race if unserialized, then release Save 1
            let mgr2 = std::sync::Arc::clone(&mgr);
            let id2 = doc_id.clone();
            let pm2 = path_main.to_string_lossy().to_string();
            let h2 = std::thread::spawn(move || mgr2.save_doc(&id2, Some(&pm2)));
            std::thread::sleep(std::time::Duration::from_millis(40));
            let _ = tx_release.send(());

            let _ = h1.join().unwrap().unwrap();
            let _ = h2.join().unwrap().unwrap();

            let on_disk = std::fs::read(&path_main).unwrap();
            let final_info = mgr.get_doc_info(&doc_id).unwrap();
            assert!(
                on_disk == rev3_bytes,
                "A5: slow Save 1 overwrote newer rev 3 on disk with stale rev 2! (on_disk len={}, rev3 len={}, dirty={})",
                on_disk.len(),
                rev3_bytes.len(),
                final_info.dirty
            );
            assert!(!final_info.dirty, "A5: doc should be clean once latest rev 3 is on disk");
        }

        // (2) Save As P1 (slow) called first, then Save As P2 (fast, via save_doc_variant) called second:
        // Final `file_path` MUST be P2 (the later save call), NEVER overwritten back to P1!
        {
            let (tx_entered, rx_entered) = std::sync::mpsc::channel::<()>();
            let (tx_release, rx_release) = std::sync::mpsc::channel::<()>();

            let mgr1 = std::sync::Arc::clone(&mgr);
            let id1 = doc_id.clone();
            let p1_s = path_p1.to_string_lossy().to_string();
            let h1 = std::thread::spawn(move || {
                mgr1.save_doc_with(&id1, Some(&p1_s), |p, b| {
                    let _ = tx_entered.send(());
                    let _ = rx_release.recv();
                    crate::atomic_write_file(p, b).map_err(crate::PdfError::Io)
                })
            });

            rx_entered.recv().unwrap();
            let mgr2 = std::sync::Arc::clone(&mgr);
            let id2 = doc_id.clone();
            let p2_s = path_p2.to_string_lossy().to_string();
            let h2 = std::thread::spawn(move || {
                mgr2.save_doc_variant(&id2, &p2_s, false, None, None)
            });
            std::thread::sleep(std::time::Duration::from_millis(40));
            let _ = tx_release.send(());

            let _ = h1.join().unwrap().unwrap();
            let _ = h2.join().unwrap().unwrap();

            let final_info = mgr.get_doc_info(&doc_id).unwrap();
            assert_eq!(
                final_info.file_path.as_deref(),
                Some(path_p2.to_str().unwrap()),
                "A5: slow Save As P1 overwrote file_path after newer Save As P2!"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    // =========================================================================
    // Lượt 5 — A6: Cache `has_signatures` on session; everyday edits on 50 MB
    // /ObjStm PDF must NOT re-parse via lopdf
    // =========================================================================

    #[test]
    fn test_l5_a6_50mb_objstm_everyday_edit_no_lopdf_reparse() {
        use lopdf::{dictionary, Document, Object, SaveOptions, Stream};

        // Build a valid ~50 MB PDF with `/ObjStm`, `/Type /XRef`, and hex-escaped font name
        // `/Times#20New#20Roman` (no signatures).
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        // Uncompressed 50 MB dummy stream referenced by page Resources (never decompressed on edit)
        let big_payload = vec![0x42u8; 50 * 1024 * 1024];
        let big_stream_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                          "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] },
            big_payload,
        )));
        let mut dummy_refs = Vec::new();
        for i in 0..40 {
            let oid = doc.add_object(dictionary! { "DummyIdx" => i as i64 });
            dummy_refs.push(Object::Reference(oid));
        }
        let cid = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 14 Tf 72 720 Td (Large 50MB PDF with ObjStm) Tj ET\n".to_vec(),
        ));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id, "Times New Roman" => font_id },
                "XObject" => dictionary! { "BigForm" => big_stream_id },
            },
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "Extras" => dummy_refs,
        });
        doc.trailer.set(b"Root", root_id);

        let opts = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .build();
        let mut pdf_50mb = Vec::with_capacity(51 * 1024 * 1024);
        doc.save_with_options(&mut pdf_50mb, opts).unwrap();
        assert!(pdf_50mb.len() >= 50 * 1024 * 1024, "fixture must be >= 50 MB");
        assert!(
            pdf_50mb.windows(7).any(|w| w == b"/ObjStm"),
            "fixture must contain /ObjStm"
        );

        let mgr = DocumentManager::new();
        let scans_before_open =
            crate::signing::LOPDF_SIG_SCAN_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        let info = mgr.open_bytes("big_50mb.pdf", pdf_50mb).unwrap();
        let scans_after_open =
            crate::signing::LOPDF_SIG_SCAN_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            scans_after_open.saturating_sub(scans_before_open),
            0,
            "A6: opening 50 MB /ObjStm PDF without /ByteRange or DocTimeStamp must run 0 lopdf scans"
        );

        let scans_before =
            crate::signing::LOPDF_SIG_SCAN_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        let t0 = std::time::Instant::now();
        mgr.add_page_annotation(
            &info.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.2,
                y: 0.2,
                contents: "Quick note on 50MB PDF".to_string(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap();
        let elapsed_ms = t0.elapsed().as_millis();
        mgr.rotate_pages(&info.doc_id, &[0], 90).unwrap();
        let scans_after =
            crate::signing::LOPDF_SIG_SCAN_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        let delta_scans = scans_after.saturating_sub(scans_before);
        println!("A6_BENCH_50MB_OBJSTM_ADD_ANNOT_MS={elapsed_ms} lopdf_sig_scans={delta_scans}");
        assert_eq!(
            delta_scans, 0,
            "A6: everyday edits on 50 MB /ObjStm PDF MUST NOT invoke lopdf signature parse (ran {delta_scans} times, took {elapsed_ms} ms)!"
        );

        // Also verify cached `has_signatures` updates across sign -> undo -> redo -> edit:
        let plain = build_plain_text_and_image_pdf();
        let mgr2 = DocumentManager::new();
        let info2 = mgr2.open_bytes("sig_cache.pdf", plain).unwrap();
        mgr2.sign_pdf(
            &info2.doc_id,
            &crate::types::SignPdfReq {
                source: crate::types::SignCertSource::SelfSigned {
                    common_name: "A6 Signer".into(),
                },
                page_index: 0,
                rect: NormRect { x: 0.1, y: 0.8, w: 0.3, h: 0.08 },
                signer_label: "A6 Signer".into(),
                reason: String::new(),
                location: String::new(),
                stamp_png_bytes: None,
            },
        )
        .unwrap();
        let signed_bytes = mgr2.get_raw_bytes(&info2.doc_id).unwrap();
        mgr2.undo(&info2.doc_id).unwrap();
        mgr2.redo(&info2.doc_id).unwrap();
        let scans_sig_before =
            crate::signing::LOPDF_SIG_SCAN_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        mgr2.add_page_annotation(
            &info2.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.5,
                y: 0.5,
                contents: "Note after redo".to_string(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap();
        let scans_sig_after =
            crate::signing::LOPDF_SIG_SCAN_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            scans_sig_after.saturating_sub(scans_sig_before),
            0,
            "A6: editing a signed doc after redo must use cached has_signatures with 0 lopdf scans"
        );
        let after_note = mgr2.get_raw_bytes(&info2.doc_id).unwrap();
        assert!(
            after_note.starts_with(&signed_bytes),
            "A6: edit after redo of signed doc must still save incrementally!"
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_l5_a7_b3_signature_verify_fixes() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        let make_sign_req = |label: &str, rect: NormRect| SignPdfReq {
            source: SignCertSource::SelfSigned {
                common_name: label.to_string(),
            },
            page_index: 0,
            rect,
            signer_label: label.to_string(),
            reason: "Approve".to_string(),
            location: "VN".to_string(),
            stamp_png_bytes: None,
        };

        // Helper: build a 1-page PDF with text at (72, 720), an existing /FT /Tx field at [72, 500, 250, 525],
        // and an unsigned split parent-child /FT /Sig field (parent has /FT /Sig /T, widget child has only /Parent).
        let build_form_pdf = || -> (Vec<u8>, lopdf::ObjectId, lopdf::ObjectId, lopdf::ObjectId) {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let cid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"BT /F1 14 Tf 72 720 Td (Original Signed Contract Text) Tj ET\n".to_vec(),
            ));
            let page_id = doc.new_object_id();
            // Existing text field widget
            let tx_widget_id = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::String(b"FullName".to_vec(), StringFormat::Literal),
                "V" => Object::String(b"".to_vec(), StringFormat::Literal),
                "Rect" => vec![72.into(), 500.into(), 250.into(), 525.into()],
                "P" => page_id,
                "F" => 4i64,
            });
            // Split parent-child unsigned signature field (parent has /FT /Sig, child widget only has /Parent)
            let sig_parent_id = doc.new_object_id();
            let sig_widget_id = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget",
                "Parent" => sig_parent_id,
                "Rect" => vec![300.into(), 80.into(), 480.into(), 140.into()],
                "P" => page_id,
                "F" => 132i64,
            });
            doc.objects.insert(
                sig_parent_id,
                Object::Dictionary(dictionary! {
                    "FT" => "Sig",
                    "T" => Object::String(b"SplitSig2".to_vec(), StringFormat::Literal),
                    "Kids" => vec![sig_widget_id.into()],
                }),
            );
            doc.objects.insert(
                page_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                    "Contents" => cid,
                    "Annots" => vec![tx_widget_id.into(), sig_widget_id.into()],
                }),
            );
            doc.objects.insert(
                pages_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
                }),
            );
            let acro_id = doc.add_object(dictionary! {
                "Fields" => vec![tx_widget_id.into(), sig_parent_id.into()],
            });
            let root_id = doc.add_object(dictionary! {
                "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro_id,
            });
            doc.trailer.set(b"Root", root_id);
            let mut out = Vec::new();
            doc.save_to(&mut out).unwrap();
            (out, tx_widget_id, sig_parent_id, sig_widget_id)
        };

        let (base_pdf, tx_widget_id, sig_parent_id, sig_widget_id) = build_form_pdf();
        // Sign #1 with RustPDF
        let mgr1 = DocumentManager::new();
        let info1 = mgr1.open_bytes("a7_base.pdf", base_pdf).unwrap();
        mgr1.sign_pdf(
            &info1.doc_id,
            &make_sign_req("Signer 1", NormRect { x: 0.08, y: 0.80, w: 0.30, h: 0.08 }),
        )
        .unwrap();
        let signed1 = mgr1.get_raw_bytes(&info1.doc_id).unwrap();

        // (A7.1) Fill the split parent-child signature field (/V set on parent_id, NOT on child widget)
        // in an incremental update with a valid detached signature covering the whole doc:
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            let placeholder_contents = vec![0u8; 4096];
            let sig_id = inc.new_document.add_object(dictionary! {
                "Type" => "Sig",
                "Filter" => "Adobe.PPKLite",
                "SubFilter" => "adbe.pkcs7.detached",
                "Name" => Object::String(b"Split Signer 2".to_vec(), StringFormat::Literal),
                "ByteRange" => vec![
                    Object::Integer(0),
                    Object::Integer(1_000_000_000),
                    Object::Integer(1_000_000_000),
                    Object::Integer(1_000_000_000),
                ],
                "Contents" => Object::String(placeholder_contents.clone(), StringFormat::Hexadecimal),
            });
            inc.opt_clone_object_to_new_document(sig_parent_id).unwrap();
            inc.new_document
                .get_dictionary_mut(sig_parent_id)
                .unwrap()
                .set(b"V", sig_id);
            // Also update the child widget's /AP (exactly like Adobe/iText/VGCA do when signing
            // a split parent-child signature field), so canonical_obj_hash detects the widget diff
            // and MUST check /V via /Parent!
            let sig_ap = inc.new_document.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 180.into(), 60.into()],
                },
                b"0.1 0.4 0.1 rg 0 0 180 60 re S\n".to_vec(),
            )));
            inc.opt_clone_object_to_new_document(sig_widget_id).unwrap();
            inc.new_document
                .get_dictionary_mut(sig_widget_id)
                .unwrap()
                .set(b"AP", dictionary! { "N" => sig_ap });
            let mut pdf2 = Vec::new();
            inc.save_to(&mut pdf2).unwrap();
            // Patch ByteRange & Contents in the appended incremental section
            let br_needle = b"[0 1000000000 1000000000 1000000000]";
            let br_pos = pdf2[signed1.len()..]
                .windows(br_needle.len())
                .position(|w| w == br_needle)
                .unwrap()
                + signed1.len();
            let c_needle = format!("<{}>", "00".repeat(4096));
            let c_pos = pdf2[signed1.len()..]
                .windows(c_needle.len())
                .position(|w| w == c_needle.as_bytes())
                .unwrap()
                + signed1.len();
            let l1 = c_pos;
            let o2 = c_pos + c_needle.len();
            let l2 = pdf2.len() - o2;
            let br_actual = format!("[0 {} {} {}]", l1, o2, l2);
            let br_padded = format!("{:<width$}", br_actual, width = br_needle.len());
            pdf2[br_pos..br_pos + br_needle.len()].copy_from_slice(br_padded.as_bytes());
            let der = crate::signing::sign_detached_for_test(
                "Split Signer 2",
                &pdf2[0..l1],
                &pdf2[o2..o2 + l2],
            )
            .unwrap();
            let mut hex_str = String::with_capacity(c_needle.len());
            hex_str.push('<');
            for b in &der {
                use std::fmt::Write;
                let _ = write!(&mut hex_str, "{:02X}", b);
            }
            while hex_str.len() < c_needle.len() - 1 {
                hex_str.push('0');
            }
            hex_str.push('>');
            pdf2[c_pos..c_pos + c_needle.len()].copy_from_slice(hex_str.as_bytes());

            let sigs = crate::signing::verify_pdf_signatures(&pdf2).unwrap();
            assert_eq!(sigs.len(), 2, "A7.1: should detect both signatures");
            assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
            assert!(sigs[1].byte_range_valid && sigs[1].crypto_valid);
            assert_eq!(
                sigs[0].subsequent_changes, "subsequent_signatures",
                "A7.1: filling split parent-child /FT /Sig field must be subsequent_signatures, got {:?}",
                sigs[0]
            );
        }

        // (A7.2) Incremental update toggling /AcroForm /NeedAppearances true + 2nd sig -> NOT content_modified
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let root_id = prev.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let acro_ref = prev
                .get_dictionary(root_id)
                .unwrap()
                .get(b"AcroForm")
                .unwrap()
                .as_reference()
                .unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            inc.opt_clone_object_to_new_document(acro_ref).unwrap();
            inc.new_document
                .get_dictionary_mut(acro_ref)
                .unwrap()
                .set(b"NeedAppearances", true);
            let mut with_na = Vec::new();
            inc.save_to(&mut with_na).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a7_na.pdf", with_na).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Signer NA", NormRect { x: 0.55, y: 0.80, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "subsequent_signatures",
                "A7.2: toggling /NeedAppearances must NOT be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (A7.3) Unreadable lopdf update -> unsigned_updates / valid_partial_revision (like 5129c35)
        {
            let enc = crate::security::encrypt_pdf_bytes(&signed1, "a7pw", "a7pw").unwrap();
            let mgr = DocumentManager::new();
            let info = mgr
                .open_detached_bytes(enc, "a7_enc.pdf".into(), None, false, Some("a7pw".into()))
                .unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Enc Signer", NormRect { x: 0.55, y: 0.80, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            let mut updated_enc = mgr.get_raw_bytes(&info.doc_id).unwrap();
            updated_enc.extend_from_slice(b"\n% trailing update\n%%EOF\n");
            let sigs = crate::pdfium_ffi::with_pdfium(|api| {
                let doc = crate::pdfium_ffi::OwnedDoc::from_bytes(
                    api,
                    updated_enc.clone(),
                    Some("a7pw"),
                )?;
                crate::signing::verify_pdf_signatures_with_doc_pw(api, &doc, &updated_enc, None)
            })
            .unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "unsigned_updates",
                "A7.3: unreadable lopdf diff must report unsigned_updates, got {:?}",
                sigs[0]
            );
            assert_eq!(sigs[0].status_detail, "valid_partial_revision");
        }

        // (A7.4a) Filling an existing /FT /Tx form field (same /Rect):
        // allowed under normal approval sig (NOT content_modified), still rejected under DocMDP P=1.
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            let ap_stream = inc.new_document.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 178.into(), 25.into()],
                },
                b"0 g 2 5 Td (Nguyen Van A) Tj\n".to_vec(),
            )));
            inc.opt_clone_object_to_new_document(tx_widget_id).unwrap();
            {
                let d = inc.new_document.get_dictionary_mut(tx_widget_id).unwrap();
                d.set(b"V", Object::String(b"Nguyen Van A".to_vec(), StringFormat::Literal));
                d.set(b"AP", dictionary! { "N" => ap_stream });
            }
            let mut filled = Vec::new();
            inc.save_to(&mut filled).unwrap();
            let sigs = crate::signing::verify_pdf_signatures(&filled).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "unsigned_updates",
                "A7.4a: filling existing /FT /Tx form field must NOT be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (A7.4b) Adding a NEW visible non-sig /FT /Tx widget in BLANK margin (NOT overlapping text at y=720)
        // followed by 2nd sig -> subsequent_signatures (NOT content_modified);
        // overlapping existing text -> STILL content_modified!
        {
            let prev = Document::load_mem(&signed1).unwrap();
            let page_id = *prev.get_pages().get(&1).unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
            let ap_stream = inc.new_document.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 140.into(), 25.into()],
                },
                b"0.95 0.95 0.95 rg 0 0 140 25 re f\n".to_vec(),
            )));
            // Blank region [350, 200, 490, 225] — far from text at (72, 720)
            let blank_widget = inc.new_document.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::String(b"MarginField".to_vec(), StringFormat::Literal),
                "Rect" => vec![350.into(), 200.into(), 490.into(), 225.into()],
                "P" => page_id,
                "AP" => dictionary! { "N" => ap_stream },
            });
            inc.opt_clone_object_to_new_document(page_id).unwrap();
            let mut annots = inc
                .get_prev_documents()
                .get_dictionary(page_id)
                .ok()
                .and_then(|d| d.get(b"Annots").ok())
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            annots.push(blank_widget.into());
            inc.new_document
                .get_dictionary_mut(page_id)
                .unwrap()
                .set(b"Annots", annots);
            let mut with_blank_widget = Vec::new();
            inc.save_to(&mut with_blank_widget).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a7_blank_w.pdf", with_blank_widget).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &make_sign_req("Signer BlankW", NormRect { x: 0.55, y: 0.80, w: 0.30, h: 0.08 }),
            )
            .unwrap();
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(
                sigs[0].subsequent_changes, "subsequent_signatures",
                "A7.4b: new visible non-sig widget NOT covering existing text must NOT be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (A7.4a-P1) DocMDP P=1 certifying sig: filling existing /FT /Tx MUST STILL be content_modified
        {
            let (base_p1, tx_p1, _, _) = build_form_pdf();
            let prev0 = Document::load_mem(&base_p1).unwrap();
            let page_id = *prev0.get_pages().get(&1).unwrap();
            let root_id = prev0.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let acro_id = prev0
                .get_dictionary(root_id)
                .unwrap()
                .get(b"AcroForm")
                .unwrap()
                .as_reference()
                .unwrap();
            let mut inc = lopdf::IncrementalDocument::create_from(base_p1.clone(), prev0);
            let placeholder_contents = vec![0u8; 4096];
            let sig_id = inc.new_document.add_object(dictionary! {
                "Type" => "Sig",
                "Filter" => "Adobe.PPKLite",
                "SubFilter" => "adbe.pkcs7.detached",
                "Name" => Object::String(b"Certifier P1".to_vec(), StringFormat::Literal),
                "Reference" => vec![Object::Dictionary(dictionary! {
                    "Type" => "SigRef",
                    "TransformMethod" => "DocMDP",
                    "TransformParams" => dictionary! {
                        "Type" => "TransformParams", "V" => "1.2", "P" => 1i64,
                    },
                })],
                "ByteRange" => vec![
                    Object::Integer(0),
                    Object::Integer(1_000_000_000),
                    Object::Integer(1_000_000_000),
                    Object::Integer(1_000_000_000),
                ],
                "Contents" => Object::String(placeholder_contents, StringFormat::Hexadecimal),
            });
            let w_id = inc.new_document.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
                "T" => Object::String(b"CertP1".to_vec(), StringFormat::Literal),
                "V" => sig_id, "P" => page_id,
                "Rect" => vec![50.into(), 50.into(), 200.into(), 100.into()],
                "F" => 132i64,
            });
            inc.opt_clone_object_to_new_document(page_id).unwrap();
            let mut annots = inc
                .get_prev_documents()
                .get_dictionary(page_id)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap()
                .clone();
            annots.push(w_id.into());
            inc.new_document
                .get_dictionary_mut(page_id)
                .unwrap()
                .set(b"Annots", annots);
            inc.opt_clone_object_to_new_document(acro_id).unwrap();
            let mut fields = inc
                .get_prev_documents()
                .get_dictionary(acro_id)
                .unwrap()
                .get(b"Fields")
                .unwrap()
                .as_array()
                .unwrap()
                .clone();
            fields.push(w_id.into());
            inc.new_document
                .get_dictionary_mut(acro_id)
                .unwrap()
                .set(b"Fields", fields);
            let mut cert_pdf = Vec::new();
            inc.save_to(&mut cert_pdf).unwrap();
            let br_needle = b"[0 1000000000 1000000000 1000000000]";
            let br_pos = cert_pdf[base_p1.len()..]
                .windows(br_needle.len())
                .position(|w| w == br_needle)
                .unwrap()
                + base_p1.len();
            let c_needle = format!("<{}>", "00".repeat(4096));
            let c_pos = cert_pdf[base_p1.len()..]
                .windows(c_needle.len())
                .position(|w| w == c_needle.as_bytes())
                .unwrap()
                + base_p1.len();
            let l1 = c_pos;
            let o2 = c_pos + c_needle.len();
            let l2 = cert_pdf.len() - o2;
            let br_actual = format!("[0 {} {} {}]", l1, o2, l2);
            let br_padded = format!("{:<width$}", br_actual, width = br_needle.len());
            cert_pdf[br_pos..br_pos + br_needle.len()].copy_from_slice(br_padded.as_bytes());
            let der = crate::signing::sign_detached_for_test(
                "Certifier P1",
                &cert_pdf[0..l1],
                &cert_pdf[o2..o2 + l2],
            )
            .unwrap();
            let mut hex_str = String::with_capacity(c_needle.len());
            hex_str.push('<');
            for b in &der {
                use std::fmt::Write;
                let _ = write!(&mut hex_str, "{:02X}", b);
            }
            while hex_str.len() < c_needle.len() - 1 {
                hex_str.push('0');
            }
            hex_str.push('>');
            cert_pdf[c_pos..c_pos + c_needle.len()].copy_from_slice(hex_str.as_bytes());

            // Now fill existing /FT /Tx after DocMDP P=1 certification:
            let prev1 = Document::load_mem(&cert_pdf).unwrap();
            let mut inc2 = lopdf::IncrementalDocument::create_from(cert_pdf.clone(), prev1);
            inc2.opt_clone_object_to_new_document(tx_p1).unwrap();
            inc2.new_document
                .get_dictionary_mut(tx_p1)
                .unwrap()
                .set(b"V", Object::String(b"Disallowed under P=1".to_vec(), StringFormat::Literal));
            let mut p1_filled = Vec::new();
            inc2.save_to(&mut p1_filled).unwrap();
            let sigs = crate::signing::verify_pdf_signatures(&p1_filled).unwrap();
            assert_eq!(sigs[0].doc_mdp_permission, 1);
            assert_eq!(
                sigs[0].subsequent_changes, "content_modified",
                "A7.4a-P1: filling existing form field under DocMDP P=1 MUST be content_modified, got {:?}",
                sigs[0]
            );
        }

        // (B3) /Contents gap comparison trims trailing 0x00 padding on both sides while still
        // rejecting genuine byte mismatches (Point 24) and all-zero placeholders:
        assert!(
            crate::signing::contents_gap_matches(b"<308201020000>", &[0x30, 0x82, 0x01, 0x02]),
            "B3: trailing zero padding in hex gap must match unpadded entry.contents"
        );
        assert!(
            crate::signing::contents_gap_matches(b"<30820102>", &[0x30, 0x82, 0x01, 0x02, 0x00, 0x00]),
            "B3: trailing zero padding in entry.contents must match unpadded hex gap"
        );
        assert!(
            crate::signing::contents_gap_matches(
                b"(0\\202\\001\\002\\000\\000)",
                &[0x30, 0x82, 0x01, 0x02]
            ),
            "B3: trailing zero padding in literal string gap must match"
        );
        assert!(
            !crate::signing::contents_gap_matches(b"<11223344>", &[0x30, 0x82, 0x01, 0x02]),
            "B3: genuine byte mismatch must still be rejected"
        );
        assert!(
            !crate::signing::contents_gap_matches(b"<0000>", &[0x00, 0x00]),
            "B3: all-zero contents must be rejected"
        );
    }

    #[test]
    fn test_l5_a8_five_redaction_holes_and_xfa() {
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        // --- Hole 1: Unbounded shading (no /BBox) overlapping redaction box MUST be removed,
        // while a second unbounded shading clipped strictly outside redaction box survives ---
        {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let fn_red = doc.add_object(dictionary! {
                "FunctionType" => 2i64,
                "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![Object::Real(1.0), Object::Real(0.0), Object::Real(0.0)],
                "C1" => vec![Object::Real(0.9), Object::Real(0.1), Object::Real(0.1)],
                "N" => 1i64,
            });
            let fn_blue = doc.add_object(dictionary! {
                "FunctionType" => 2i64,
                "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![Object::Real(0.0), Object::Real(0.0), Object::Real(1.0)],
                "C1" => vec![Object::Real(0.1), Object::Real(0.1), Object::Real(0.9)],
                "N" => 1i64,
            });
            // Shading 1: valid Type 1 (Function-based) WITHOUT /BBox, unclipped ->
            // uses a 2-input FunctionType 4 PostScript calculator returning RGB (1, 0, 0).
            let fn_t1 = doc.add_object(Stream::new(
                dictionary! {
                    "FunctionType" => 4i64,
                    "Domain" => vec![0.into(), 595.into(), 0.into(), 842.into()],
                    "Range" => vec![0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into()],
                },
                b"{ pop pop 1 0 0 }".to_vec(),
            ));
            let _ = fn_red;
            let sh1_unbounded = doc.add_object(dictionary! {
                "ShadingType" => 1i64,
                "ColorSpace" => "DeviceRGB",
                "Domain" => vec![0.into(), 595.into(), 0.into(), 842.into()],
                "Function" => fn_t1,
            });
            // Shading 2: Type 2 axial clipped to [400, 600, 500, 700] in its OWN content stream
            let sh2 = doc.add_object(dictionary! {
                "ShadingType" => 2i64,
                "ColorSpace" => "DeviceRGB",
                "Coords" => vec![400.into(), 600.into(), 500.into(), 700.into()],
                "Extend" => vec![Object::Boolean(true), Object::Boolean(true)],
                "Function" => fn_blue,
            });
            let c_sh1 = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q /Sh1 sh Q\n".to_vec(),
            ));
            let c_sh2 = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 400 600 100 100 re W n /Sh2 sh Q\n".to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Shading" => dictionary! { "Sh1" => sh1_unbounded, "Sh2" => sh2 },
                },
                "Contents" => vec![c_sh1.into(), c_sh2.into()],
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root_id);
            let mut pdf_bytes = Vec::new();
            doc.save_to(&mut pdf_bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a8_shading.pdf", pdf_bytes).unwrap();
            // Redact PDF box [50, 50, 200, 200] (bottom-left quadrant)
            mgr.apply_redactions(
                &info.doc_id,
                0,
                &[NormRect {
                    x: 50.0 / 595.0,
                    y: 1.0 - 200.0 / 842.0,
                    w: 150.0 / 595.0,
                    h: 150.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let out_bytes = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let out_doc = Document::load_mem(&out_bytes).unwrap();
            let shading_count = out_doc
                .objects
                .values()
                .filter(|o| o.as_dict().ok().is_some_and(|d| d.has(b"ShadingType")))
                .count();
            assert_eq!(
                shading_count, 1,
                "A8(1): unbounded shading /Sh1 overlapping redaction MUST be removed while clipped /Sh2 survives (got {shading_count} shadings)"
            );
        }

        // --- Hole 2: Text object where FPDFPageObj_GetBounds fails (empty Type3 glyphs)
        // redacted in the MIDDLE (not covering origin (72, 700)) MUST be removed ---
        {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            // Type 3 font whose glyphs emit width only (no ink) -> FPDFPageObj_GetBounds returns 0,
            // while FPDFText_GetCharBox / GetLooseCharBox still places characters across x=72..252!
            let empty_glyph = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"600 0 d0\n".to_vec(),
            ));
            let mut char_procs = lopdf::Dictionary::new();
            let mut diffs: Vec<Object> = vec![Object::Integer(65)];
            let mut widths: Vec<Object> = Vec::new();
            for code in 65u8..=90u8 {
                let name = format!("G{code}");
                char_procs.set(name.as_bytes(), empty_glyph);
                diffs.push(Object::Name(name.into_bytes()));
                widths.push(Object::Integer(600));
            }
            let enc_id = doc.add_object(dictionary! {
                "Type" => "Encoding",
                "Differences" => diffs,
            });
            let t3_font_id = doc.add_object(dictionary! {
                "Type" => "Font",
                "Subtype" => "Type3",
                "FontBBox" => vec![0.into(), 0.into(), 0.into(), 0.into()],
                "FontMatrix" => vec![
                    Object::Real(0.001), Object::Real(0.0),
                    Object::Real(0.0), Object::Real(0.001),
                    Object::Real(0.0), Object::Real(0.0),
                ],
                "CharProcs" => char_procs,
                "Encoding" => enc_id,
                "FirstChar" => 65i64,
                "LastChar" => 90i64,
                "Widths" => widths,
            });
            // 18 chars * (20 * 0.6 = 12 pt) = 216 pt wide -> x = 72..288 at y = 700
            let cid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"BT /F3 20 Tf 72 700 Td (AAAAAESECRETZZZZZZ) Tj ET\n".to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F3" => t3_font_id } },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root_id);
            let mut pdf_bytes = Vec::new();
            doc.save_to(&mut pdf_bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a8_nobounds_text.pdf", pdf_bytes).unwrap();
            // Redact ONLY the middle [140, 690, 220, 725] (origin x=72 is OUTSIDE this box!)
            mgr.apply_redactions(
                &info.doc_id,
                0,
                &[NormRect {
                    x: 140.0 / 595.0,
                    y: 1.0 - 725.0 / 842.0,
                    w: 80.0 / 595.0,
                    h: 35.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let extracted = mgr.extract_page_text(&info.doc_id, 0).unwrap();
            assert!(
                !extracted.contains("SECRET"),
                "A8(2): text object without GetBounds overlapping redaction in middle MUST be removed (got {:?})",
                extracted
            );
        }

        // --- Hole 3: /StructElem /K as indirect Reference to Array containing /OBJR to redacted Link ---
        {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let page_id = doc.new_object_id();
            let link_id = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Link",
                "Rect" => vec![72.into(), 600.into(), 250.into(), 630.into()],
                "A" => dictionary! {
                    "S" => "URI",
                    "URI" => Object::String(
                        b"https://secret-a8-link.example/token999".to_vec(),
                        StringFormat::Literal,
                    ),
                },
            });
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), Vec::new()));
            doc.objects.insert(
                page_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Contents" => cid,
                    "Annots" => vec![link_id.into()],
                }),
            );
            doc.objects.insert(
                pages_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
                }),
            );
            let objr_id = doc.add_object(dictionary! {
                "Type" => "OBJR",
                "Pg" => page_id,
                "Obj" => link_id,
            });
            // Indirect /K array!
            let k_arr_id = doc.add_object(Object::Array(vec![objr_id.into()]));
            let sr_id = doc.new_object_id();
            let elem_id = doc.add_object(dictionary! {
                "Type" => "StructElem", "S" => "Link", "P" => sr_id,
                "Pg" => page_id,
                "K" => k_arr_id,
            });
            doc.objects.insert(
                sr_id,
                Object::Dictionary(dictionary! {
                    "Type" => "StructTreeRoot",
                    "K" => vec![elem_id.into()],
                }),
            );
            let root_id = doc.add_object(dictionary! {
                "Type" => "Catalog", "Pages" => pages_id, "StructTreeRoot" => sr_id,
            });
            doc.trailer.set(b"Root", root_id);
            let mut pdf_bytes = Vec::new();
            doc.save_to(&mut pdf_bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a8_indirect_k.pdf", pdf_bytes.clone()).unwrap();
            mgr.apply_redactions(
                &info.doc_id,
                0,
                &[NormRect {
                    x: 65.0 / 595.0,
                    y: 1.0 - 635.0 / 842.0,
                    w: 195.0 / 595.0,
                    h: 40.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let out_bytes = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let out_doc = Document::load_mem(&out_bytes).unwrap();
            let mut found_link_secret = out_bytes
                .windows(b"secret-a8-link".len())
                .any(|w| w == b"secret-a8-link");
            for obj in out_doc.objects.values() {
                if let Ok(s) = obj.as_stream() {
                    let dec = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                    if dec.windows(b"secret-a8-link".len()).any(|w| w == b"secret-a8-link") {
                        found_link_secret = true;
                    }
                }
            }
            assert!(
                !found_link_secret,
                "A8(3): indirect /StructElem /K array /OBJR kept redacted Link URI alive!"
            );
            // Also test strip_post_redaction_artifacts directly on a PDF with indirect /K array
            // (so PDFium cannot inline /K before lopdf sees it):
            let post3 = crate::redact::RedactionPostInfo {
                touched_mcids: std::collections::HashSet::new(),
                touched_inline_texts: std::collections::HashSet::new(),
                removed_pattern_suspect: false,
                removed_shading: false,
                scrubbed_or_removed_image: false,
                has_overlapping_annots: true,
                pdf_boxes: vec![[65.0, 595.0, 260.0, 635.0]],
                redacted_only_image_raw_streams: Vec::new(),
            };
            let (stripped3, _) =
                crate::redact::strip_post_redaction_artifacts(&pdf_bytes, 0, &post3).unwrap();
            assert!(
                !stripped3
                    .windows(b"secret-a8-link".len())
                    .any(|w| w == b"secret-a8-link"),
                "A8(3)-direct: indirect /StructElem /K array /OBJR kept redacted Link URI alive!"
            );
        }

        // --- Hole 4 + /XFA: Inline /Catalog /AcroForm with indirect /Fields and /XFA ---
        {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let p1_id = doc.new_object_id();
            let p2_id = doc.new_object_id();
            let w1 = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::String(b"TaxId".to_vec(), StringFormat::Literal),
                "V" => Object::String(b"TAX-SECRET-888".to_vec(), StringFormat::Literal),
                "Rect" => vec![72.into(), 600.into(), 250.into(), 630.into()],
                "P" => p1_id,
            });
            let w2 = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::String(b"TaxId".to_vec(), StringFormat::Literal),
                "V" => Object::String(b"TAX-SECRET-888".to_vec(), StringFormat::Literal),
                "Rect" => vec![72.into(), 600.into(), 250.into(), 630.into()],
                "P" => p2_id,
            });
            let c1 = doc.add_object(Stream::new(lopdf::Dictionary::new(), Vec::new()));
            let c2 = doc.add_object(Stream::new(lopdf::Dictionary::new(), Vec::new()));
            doc.objects.insert(
                p1_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Contents" => c1,
                    "Annots" => vec![w1.into()],
                }),
            );
            doc.objects.insert(
                p2_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Contents" => c2,
                    "Annots" => vec![w2.into()],
                }),
            );
            doc.objects.insert(
                pages_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Pages", "Kids" => vec![p1_id.into(), p2_id.into()], "Count" => 2,
                }),
            );
            // Indirect /Fields array + /XFA stream inside an INLINE /Catalog /AcroForm dict!
            let fields_arr_id = doc.add_object(Object::Array(vec![w1.into(), w2.into()]));
            let xfa_stream_id = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"<xdp:xdp><datasets><TaxId>XFA_SECRET_999</TaxId></datasets></xdp:xdp>".to_vec(),
            ));
            let root_id = doc.add_object(dictionary! {
                "Type" => "Catalog",
                "Pages" => pages_id,
                "AcroForm" => dictionary! {
                    "Fields" => fields_arr_id,
                    "XFA" => xfa_stream_id,
                },
            });
            doc.trailer.set(b"Root", root_id);
            let mut pdf_bytes = Vec::new();
            doc.save_to(&mut pdf_bytes).unwrap();

            // Check both end-to-end apply_redactions AND direct strip_post_redaction_artifacts
            // (decompressed streams + objects) so neither inline /AcroForm nor Flate /XFA hides leaks!
            let contains_secret = |bytes: &[u8], needle: &[u8]| -> bool {
                if bytes.windows(needle.len()).any(|w| w == needle) {
                    return true;
                }
                if let Ok(d) = Document::load_mem(bytes) {
                    for obj in d.objects.values() {
                        if let Ok(s) = obj.as_stream() {
                            let dec = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                            if dec.windows(needle.len()).any(|w| w == needle) {
                                return true;
                            }
                        }
                    }
                }
                false
            };

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("a8_inline_acro_xfa.pdf", pdf_bytes.clone()).unwrap();
            mgr.apply_redactions(
                &info.doc_id,
                0,
                &[NormRect {
                    x: 65.0 / 595.0,
                    y: 1.0 - 635.0 / 842.0,
                    w: 195.0 / 595.0,
                    h: 40.0 / 842.0,
                }],
                [0, 0, 0, 255],
            )
            .unwrap();
            let out_bytes = mgr.get_raw_bytes(&info.doc_id).unwrap();
            assert!(
                !contains_secret(&out_bytes, b"TAX-SECRET-888"),
                "A8(4): inline /AcroForm + indirect /Fields leaked sibling TaxId value!"
            );
            assert!(
                !contains_secret(&out_bytes, b"XFA_SECRET_999"),
                "A8(4): /XFA stream MUST be stripped when redaction touches a form widget!"
            );
        }

        // --- Hole 5: strip_post_redaction_artifacts when Document::load_mem fails ---
        {
            let empty_post = crate::redact::RedactionPostInfo {
                touched_mcids: std::collections::HashSet::new(),
                touched_inline_texts: std::collections::HashSet::new(),
                removed_pattern_suspect: false,
                removed_shading: false,
                scrubbed_or_removed_image: false,
                has_overlapping_annots: false,
                pdf_boxes: Vec::new(),
                redacted_only_image_raw_streams: Vec::new(),
            };
            // Unreadable bytes WITH /Thumb or /StructTreeRoot -> MUST error (fail closed)
            let fake_with_thumb = b"%PDF-1.7\n<< /Thumb 9 0 R >>\n%%CORRUPT";
            assert!(
                crate::redact::strip_post_redaction_artifacts(fake_with_thumb, 0, &empty_post)
                    .is_err(),
                "A8(5): unreadable PDF with /Thumb MUST return Err, not Ok!"
            );
            let fake_with_struct = b"%PDF-1.7\n<< /StructTreeRoot 9 0 R >>\n%%CORRUPT";
            assert!(
                crate::redact::strip_post_redaction_artifacts(fake_with_struct, 0, &empty_post)
                    .is_err(),
                "A8(5): unreadable PDF with /StructTreeRoot MUST return Err, not Ok!"
            );
            // Unreadable bytes WITHOUT /Thumb, /StructTreeRoot, annots, or shading -> allowed
            let fake_clean = b"%PDF-1.7\n<< /Type /Page >>\n%%CORRUPT";
            assert!(
                crate::redact::strip_post_redaction_artifacts(fake_clean, 0, &empty_post).is_ok(),
                "A8(5): unreadable PDF without /Thumb or /StructTreeRoot should pass through"
            );
            // Build a valid PDF with /Thumb and `/Prev -1` in trailer: `lopdf::Document::load_mem`
            // rejects `/Prev -1` with `Xref(PrevStart)` while PDFium still loads and repairs it!
            // Verify normal PDF with `/Thumb` gets `/Thumb` cleanly stripped by post-redaction pass
            let o1 = b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n";
            let o2 = b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n";
            let o3 = b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Thumb 4 0 R >>\nendobj\n";
            let o4 = b"4 0 obj\n<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length 12 >>\nstream\nAAAAAAAAAAAA\nendstream\nendobj\n";
            let mut raw_thumb_pdf = b"%PDF-1.4\n".to_vec();
            let mut offs = Vec::new();
            for o in [o1.as_slice(), o2, o3, o4] {
                offs.push(raw_thumb_pdf.len());
                raw_thumb_pdf.extend_from_slice(o);
            }
            let xref_off = raw_thumb_pdf.len();
            raw_thumb_pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
            for off in offs {
                raw_thumb_pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
            }
            raw_thumb_pdf.extend_from_slice(
                format!(
                    "trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
                )
                .as_bytes(),
            );
            let (repaired, modified) =
                crate::redact::strip_post_redaction_artifacts(&raw_thumb_pdf, 0, &empty_post)
                    .expect("A8(5): strip_post_redaction_artifacts should strip /Thumb");
            assert!(modified);
            let rep_doc = Document::load_mem(&repaired).unwrap();
            let rep_p1 = *rep_doc.get_pages().get(&1).unwrap();
            assert!(
                !rep_doc.get_dictionary(rep_p1).unwrap().has(b"Thumb"),
                "A8(5): post-redaction PDF must have /Thumb stripped!"
            );
        }
    }

    #[test]
    fn test_l5_a9_b4_encrypted_bom_direct_eff_xrefstm_and_owner_pw() {
        use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
        use lopdf::{
            dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions,
            SaveOptions,
        };
        use std::collections::BTreeMap;
        use std::sync::Arc;

        let plain = build_plain_text_and_image_pdf();

        // --- A9(1): UTF-8 BOM before %PDF- on encrypted PDF ---
        {
            let enc = crate::security::encrypt_pdf_bytes(&plain, "bompw", "bomowner").unwrap();
            let mut with_bom = vec![0xEF, 0xBB, 0xBF];
            with_bom.extend_from_slice(&enc);
            let prot = crate::security::extract_protection(&with_bom, Some("bompw"))
                .expect("A9(1): extract_protection must handle leading UTF-8 BOM before %PDF-");
            assert!(prot.is_some(), "A9(1): BOM encrypted PDF must yield Some(prot)");
            let mgr = DocumentManager::new();
            let info = mgr
                .open_detached_bytes(
                    with_bom,
                    "bom_enc.pdf".into(),
                    None,
                    false,
                    Some("bompw".into()),
                )
                .unwrap();
            let ext = mgr.extract_pages_to_doc(&info.doc_id, &[0]).unwrap();
            let ext_bytes = mgr.get_raw_bytes(&ext.doc_id).unwrap();
            crate::pdfium_ffi::with_pdfium(|api| {
                assert!(crate::pdfium_ffi::OwnedDoc::from_bytes(api, ext_bytes.clone(), None).is_err());
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, ext_bytes, Some("bompw"))?;
                assert!(d.is_encrypted());
                Ok(())
            })
            .unwrap();
        }

        // --- A9(2): Owner-only PDF with DIRECT inline `/Encrypt <<...>>` in trailer ---
        {
            let enc_owner =
                crate::security::encrypt_pdf_bytes(&plain, "", "DirectOwner9").unwrap();
            let mut d = Document::load_mem_with_options(
                &enc_owner,
                lopdf::LoadOptions::with_password(""),
            )
            .unwrap();
            let enc_state = d.encryption_state.clone().unwrap();
            // Re-encrypt and replace trailer `/Encrypt N 0 R` with DIRECT inline `/Encrypt <<...>>`
            d.encrypt(&enc_state).unwrap();
            let enc_ref = d.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
            let enc_dict = d.get_dictionary(enc_ref).unwrap().clone();
            d.trailer.set(b"Encrypt", Object::Dictionary(enc_dict));
            d.objects.remove(&enc_ref);
            let mut direct_enc_pdf = Vec::new();
            d.save_with_options(
                &mut direct_enc_pdf,
                SaveOptions::builder().use_xref_streams(false).build(),
            )
            .unwrap();
            let prot = crate::security::extract_protection(&direct_enc_pdf, None)
                .expect("A9(2): owner-only PDF with direct inline /Encrypt must succeed");
            assert!(
                prot.is_some(),
                "A9(2): owner-only direct /Encrypt must return Some(prot)"
            );
        }

        // --- A9(3a): `/EFF /StdCF` matching `/StmF /StdCF` handled normally ---
        {
            let enc = crate::security::encrypt_pdf_bytes(&plain, "EffSameU", "EffSameO").unwrap();
            let mut d = Document::load_mem(&enc).unwrap();
            let enc_ref = d.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
            d.get_dictionary_mut(enc_ref)
                .unwrap()
                .set(b"EFF", Object::Name(b"StdCF".to_vec()));
            let mut eff_same = Vec::new();
            d.save_to(&mut eff_same).unwrap();
            let prot = crate::security::extract_protection(&eff_same, Some("EffSameU"))
                .expect("A9(3a): /EFF matching /StmF must be accepted normally");
            assert!(prot.is_some());
        }

        // --- A9(3b): Indirect `/CF`, `/O`, `/U` inside `/Encrypt` ---
        {
            let enc = crate::security::encrypt_pdf_bytes(&plain, "indcfU", "indcfO").unwrap();
            let mut d = Document::load_mem(&enc).unwrap();
            let enc_ref = d.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
            let cf_obj = d.get_dictionary(enc_ref).unwrap().get(b"CF").unwrap().clone();
            let o_obj = d.get_dictionary(enc_ref).unwrap().get(b"O").unwrap().clone();
            let u_obj = d.get_dictionary(enc_ref).unwrap().get(b"U").unwrap().clone();
            let cf_id = d.add_object(cf_obj);
            let o_id = d.add_object(o_obj);
            let u_id = d.add_object(u_obj);
            {
                let ed = d.get_dictionary_mut(enc_ref).unwrap();
                ed.set(b"CF", Object::Reference(cf_id));
                ed.set(b"O", Object::Reference(o_id));
                ed.set(b"U", Object::Reference(u_id));
            }
            let mut ind_cf_pdf = Vec::new();
            d.save_to(&mut ind_cf_pdf).unwrap();
            let prot = crate::security::extract_protection(&ind_cf_pdf, Some("indcfU"))
                .expect("A9(3b): indirect /CF, /O, /U in /Encrypt must succeed");
            assert!(prot.is_some());
        }

        // --- A9(3c): V4 PDF with `/CFM /None` crypt filter ---
        {
            let enc = crate::security::encrypt_pdf_bytes(&plain, "noneU", "noneO").unwrap();
            let mut d = Document::load_mem(&enc).unwrap();
            let enc_ref = d.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
            {
                let ed = d.get_dictionary_mut(enc_ref).unwrap();
                ed.set(
                    b"CF",
                    dictionary! {
                        "NoneCF" => dictionary! { "Type" => "CryptFilter", "CFM" => "None" },
                    },
                );
                ed.set(b"StmF", Object::Name(b"NoneCF".to_vec()));
                ed.set(b"StrF", Object::Name(b"NoneCF".to_vec()));
            }
            let mut cfm_none_pdf = Vec::new();
            d.save_to(&mut cfm_none_pdf).unwrap();
            let prot = crate::security::extract_protection(&cfm_none_pdf, Some("noneU"))
                .expect("A9(3c): /CFM /None must be accepted cleanly");
            assert!(prot.is_some());
        }

        // --- A9(4): Encrypted XRefStream (`/Type /XRef`) PDF with indirect `/ID` ---
        {
            let enc = crate::security::encrypt_pdf_bytes(&plain, "xrefU", "xrefO").unwrap();
            let mut d = Document::load_mem(&enc).unwrap();
            let id_val = d.trailer.get(b"ID").unwrap().clone();
            let id_ref = d.add_object(id_val);
            d.trailer.set(b"ID", Object::Reference(id_ref));
            let mut xref_ind_id = Vec::new();
            d.save_with_options(
                &mut xref_ind_id,
                SaveOptions::builder().use_xref_streams(true).build(),
            )
            .unwrap();
            let loaded = crate::security::load_lopdf_decrypted(&xref_ind_id, "xrefU")
                .expect("A9(4): load_lopdf_decrypted must handle XRefStream + indirect /ID");
            assert!(
                matches!(
                    loaded.reference_table.cross_reference_type,
                    lopdf::xref::XrefType::CrossReferenceStream
                ),
                "A9(4): patched trailer must preserve CrossReferenceStream type"
            );
        }

        // --- B4: V4 (AES-128) and V5 (AES-256 R6) with restricted perms opened by user AND owner pw ---
        for (label, is_v5) in [("V4-AES128", false), ("V5-AES256", true)] {
            let mut d = Document::load_mem(&plain).unwrap();
            let perms = Permissions::PRINTABLE; // restricted: no COPYABLE, no MODIFIABLE
            let state = if is_v5 {
                let mut cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
                cf.insert(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter));
                let key = [0x42u8; 32];
                d.version = "2.0".to_string();
                EncryptionState::try_from(EncryptionVersion::V5 {
                    encrypt_metadata: true,
                    crypt_filters: cf,
                    file_encryption_key: &key,
                    stream_filter: b"StdCF".to_vec(),
                    string_filter: b"StdCF".to_vec(),
                    owner_password: "OwnerB4Password!",
                    user_password: "UserB4Password!",
                    permissions: perms,
                })
                .unwrap()
            } else {
                let mut cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
                cf.insert(b"StdCF".to_vec(), Arc::new(Aes128CryptFilter));
                d.version = "1.6".to_string();
                EncryptionState::try_from(EncryptionVersion::V4 {
                    document: &d,
                    encrypt_metadata: true,
                    crypt_filters: cf,
                    stream_filter: b"StdCF".to_vec(),
                    string_filter: b"StdCF".to_vec(),
                    owner_password: "OwnerB4Password!",
                    user_password: "UserB4Password!",
                    permissions: perms,
                })
                .unwrap()
            };
            d.encrypt(&state).unwrap();
            let mut enc_pdf = Vec::new();
            d.save_to(&mut enc_pdf).unwrap();

            for (pw_role, open_pw) in [("user", "UserB4Password!"), ("owner", "OwnerB4Password!")] {
                let mgr = DocumentManager::new();
                let info = mgr
                    .open_detached_bytes(
                        enc_pdf.clone(),
                        format!("{label}_{pw_role}.pdf"),
                        None,
                        false,
                        Some(open_pw.to_string()),
                    )
                    .unwrap_or_else(|e| panic!("B4 {label}/{pw_role}: open failed: {e}"));
                mgr.add_page_annotation(
                    &info.doc_id,
                    0,
                    &crate::CreateAnnotationReq::Note {
                        x: 0.2,
                        y: 0.2,
                        contents: format!("Note {label} {pw_role}"),
                        color_rgba: [255, 220, 0, 255],
                    },
                )
                .unwrap_or_else(|e| panic!("B4 {label}/{pw_role}: add_page_annotation failed: {e}"));
                mgr.rotate_pages(&info.doc_id, &[0], 90)
                    .unwrap_or_else(|e| panic!("B4 {label}/{pw_role}: rotate_pages failed: {e}"));
                let after = mgr.get_raw_bytes(&info.doc_id).unwrap();
                crate::pdfium_ffi::with_pdfium(|api| {
                    assert!(
                        crate::pdfium_ffi::OwnedDoc::from_bytes(api, after.clone(), None).is_err(),
                        "B4 {label}/{pw_role}: saved PDF must still reject empty password"
                    );
                    let du = crate::pdfium_ffi::OwnedDoc::from_bytes(
                        api,
                        after.clone(),
                        Some("UserB4Password!"),
                    )?;
                    assert!(du.is_encrypted());
                    let do_ = crate::pdfium_ffi::OwnedDoc::from_bytes(
                        api,
                        after.clone(),
                        Some("OwnerB4Password!"),
                    )?;
                    assert!(do_.is_encrypted());
                    Ok(())
                })
                .unwrap();
            }
        }
    }

    #[test]
    fn test_l5_a10_verify_atomic_snapshot_no_closed_cache_reinsert_and_save_after_close() {
        let plain = build_plain_text_and_image_pdf();

        // --- A10(3): save_doc finishes writing to disk while tab is closed mid-write -> Ok ---
        {
            let mgr = std::sync::Arc::new(DocumentManager::new());
            let info = mgr.open_bytes("a10_close_mid_save.pdf", plain.clone()).unwrap();
            let doc_id = info.doc_id.clone();
            let out_path = std::env::temp_dir().join(format!(
                "rustpdf_l5_a10_save_close_{}.pdf",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&out_path);
            let mgr_for_close = std::sync::Arc::clone(&mgr);
            let doc_id_for_close = doc_id.clone();
            let save_res = mgr.save_doc_with(&doc_id, Some(out_path.to_str().unwrap()), |p, bytes| {
                std::fs::write(p, bytes).map_err(crate::PdfError::Io)?;
                // Close tab AFTER disk write succeeded but BEFORE save_doc_with re-locks sessions:
                mgr_for_close.close_doc(&doc_id_for_close);
                Ok(())
            });
            assert!(
                save_res.is_ok(),
                "A10(3): save_doc after disk write succeeded while tab closed must return Ok, got {:?}",
                save_res
            );
            assert!(out_path.exists());
            let _ = std::fs::remove_file(&out_path);
        }

        // --- A10(2): close_doc while with_cached_doc snapshot already taken MUST NOT re-insert into cache ---
        {
            let mgr = std::sync::Arc::new(DocumentManager::new());
            let info = mgr.open_bytes("a10_closed_cache.pdf", plain.clone()).unwrap();
            let doc_id = info.doc_id.clone();
            let rev = info.revision;
            let raw_arc = std::sync::Arc::new(plain.clone());

            // Simulate exact race: `load_snapshot` runs BEFORE `PDFIUM_LOCK`, and inside the
            // snapshot window (before `with_cached_doc` acquires `PDFIUM_LOCK`), `close_doc` runs!
            let mgr_close = std::sync::Arc::clone(&mgr);
            let id_close = doc_id.clone();
            let _ = crate::pdfium_ffi::with_cached_doc(
                &doc_id,
                rev,
                move || {
                    let snap = (raw_arc, None);
                    mgr_close.close_doc(&id_close);
                    Ok(snap)
                },
                |_api, doc| Ok(doc.page_count()),
            );
            assert!(
                !crate::pdfium_ffi::is_doc_in_read_cache(&doc_id),
                "A10(2): closed doc MUST NOT be re-inserted into global READ_DOC_CACHE!"
            );
        }

        // --- A10(1): verify_pdf_signatures takes (rev, bytes, pw) in a single sessions lock ---
        #[cfg(windows)]
        {
            use crate::types::{SignCertSource, SignPdfReq};
            let mgr = std::sync::Arc::new(DocumentManager::new());
            let info = mgr.open_bytes("a10_verify.pdf", plain).unwrap();
            mgr.sign_pdf(
                &info.doc_id,
                &SignPdfReq {
                    source: SignCertSource::SelfSigned {
                        common_name: "A10 Signer".into(),
                    },
                    page_index: 0,
                    rect: NormRect { x: 0.1, y: 0.8, w: 0.3, h: 0.08 },
                    signer_label: "A10 Signer".into(),
                    reason: String::new(),
                    location: String::new(),
                    stamp_png_bytes: None,
                },
            )
            .unwrap();
            let sigs = mgr.verify_pdf_signatures(&info.doc_id).unwrap();
            assert_eq!(sigs.len(), 1);
            assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
        }
    }

    #[test]
    fn test_l5_final_everyday_ops_render_parity() {
        use crate::types::{CompressPreset, MergeInput, OrganizeStep};
        use lopdf::{dictionary, Document, Object, Stream};

        // Build a 3-page normal PDF with distinct text + colored rectangle per page.
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let page_specs: [(&str, &str); 3] = [
            ("Page 1 Alpha", "0.9 0.1 0.1 rg 72 500 180 80 re f\n"),
            ("Page 2 Beta", "0.1 0.7 0.2 rg 150 400 180 80 re f\n"),
            ("Page 3 Gamma", "0.1 0.2 0.9 rg 250 300 180 80 re f\n"),
        ];
        let mut kids = Vec::new();
        for (label, rect_cmd) in page_specs {
            let content = format!(
                "{rect_cmd}0 0 0 rg BT /F1 18 Tf 72 720 Td ({label}) Tj ET\n"
            );
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), content.into_bytes()));
            let pid = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                "Contents" => cid,
            });
            kids.push(pid.into());
        }
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => 3i64,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut orig_pdf = Vec::new();
        doc.save_to(&mut orig_pdf).unwrap();

        let pid = std::process::id();
        let work_dir = std::env::temp_dir().join(format!("rustpdf_l5_everyday_{pid}"));
        let _ = std::fs::remove_dir_all(&work_dir);
        std::fs::create_dir_all(&work_dir).unwrap();

        let render_all = |mgr: &DocumentManager, doc_id: &str| -> Vec<(Vec<u8>, String)> {
            let info = mgr.get_doc_info(doc_id).unwrap();
            (0..info.page_count)
                .map(|i| {
                    let bmp = mgr.render_page_bmp(doc_id, i, 1.0).unwrap();
                    let txt = mgr.extract_page_text(doc_id, i).unwrap();
                    (bmp, txt)
                })
                .collect()
        };

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("everyday.pdf", orig_pdf.clone()).unwrap();
        let doc_id = info.doc_id.clone();
        let orig_renders = render_all(&mgr, &doc_id);
        assert_eq!(orig_renders.len(), 3);
        assert!(orig_renders[0].1.contains("Page 1 Alpha"));
        assert!(orig_renders[1].1.contains("Page 2 Beta"));
        assert!(orig_renders[2].1.contains("Page 3 Gamma"));

        // 1. Edit text: add text + replace text on page 0 -> page 0 changes, pages 1 & 2 identical
        mgr.add_text_object(
            &doc_id,
            0,
            "Added Line",
            0.15,
            0.55,
            "Arial",
            false,
            false,
            16.0,
            [20, 20, 20, 255],
        )
        .unwrap();
        let objs0 = mgr.list_page_objects(&doc_id, 0).unwrap();
        let added_idx = objs0
            .iter()
            .rev()
            .find(|o| o.obj_type == "text")
            .expect("added text object must appear in list_page_objects")
            .index;
        mgr.replace_text_object(
            &doc_id,
            0,
            added_idx,
            "Edited Line",
            "Arial",
            false,
            false,
            16.0,
            [20, 20, 20, 255],
        )
        .unwrap();
        let after_text = render_all(&mgr, &doc_id);
        assert_ne!(after_text[0].0, orig_renders[0].0, "page 0 image must reflect edited text");
        assert!(after_text[0].1.contains("Edited Line"));
        assert_eq!(after_text[1].0, orig_renders[1].0, "page 1 must stay identical after page 0 text edit");
        assert_eq!(after_text[2].0, orig_renders[2].0, "page 2 must stay identical after page 0 text edit");

        // 2. Annotation on page 1 -> page 1 annot added, pages 0 & 2 unchanged
        mgr.add_page_annotation(
            &doc_id,
            1,
            &crate::CreateAnnotationReq::Highlight {
                rects: vec![NormRect { x: 0.12, y: 0.12, w: 0.35, h: 0.04 }],
                color_rgba: [255, 230, 0, 180],
            },
        )
        .unwrap();
        let after_annot = render_all(&mgr, &doc_id);
        assert_eq!(mgr.list_page_annotations(&doc_id, 1).unwrap().len(), 1);
        assert_ne!(after_annot[1].0, orig_renders[1].0, "page 1 image must reflect highlight annotation");
        assert_eq!(after_annot[0].0, after_text[0].0);
        assert_eq!(after_annot[2].0, orig_renders[2].0);

        // 3. Rotate page 2 by 90 degrees (1 step of 90°) -> dimensions swap & page 2 renders differently
        let info_rot = mgr.rotate_pages(&doc_id, &[2], 1).unwrap();
        assert_eq!(info_rot.pages[2].rotation, 1);
        assert!((info_rot.pages[2].width_pt - 842.0).abs() < 1.0);
        let after_rot = render_all(&mgr, &doc_id);
        assert_ne!(after_rot[2].0, orig_renders[2].0);
        assert_eq!(after_rot[0].0, after_annot[0].0);
        assert_eq!(after_rot[1].0, after_annot[1].0);

        // 4. Organize / reorder pages [2, 0, 1] -> pages move with exact visual parity
        mgr.organize_pages(
            &doc_id,
            &[
                OrganizeStep::ExistingPage { page_index: 2, rotate_delta: 0 },
                OrganizeStep::ExistingPage { page_index: 0, rotate_delta: 0 },
                OrganizeStep::ExistingPage { page_index: 1, rotate_delta: 0 },
            ],
        )
        .unwrap();
        let after_org = render_all(&mgr, &doc_id);
        assert!(after_org[0].1.contains("Page 3 Gamma"));
        assert!(after_org[1].1.contains("Edited Line"));
        assert!(after_org[2].1.contains("Page 2 Beta"));
        assert_eq!(after_org[0].0, after_rot[2].0, "reordered page 0 must match old rotated page 2");
        assert_eq!(after_org[1].0, after_rot[0].0, "reordered page 1 must match old page 0");
        assert_eq!(after_org[2].0, after_rot[1].0, "reordered page 2 must match old page 1");

        // 5. Split -> two files matching current page slices
        let split_dir = work_dir.join("split");
        std::fs::create_dir_all(&split_dir).unwrap();
        let split_files = mgr
            .split_pdf_to_folder(
                &doc_id,
                &[vec![0], vec![1, 2]],
                split_dir.to_str().unwrap(),
                "part",
            )
            .unwrap();
        assert_eq!(split_files.len(), 2);
        let s1 = mgr.open_pdf(&split_files[0], None).unwrap();
        let s2 = mgr.open_pdf(&split_files[1], None).unwrap();
        let s1_renders = render_all(&mgr, &s1.doc_id);
        let s2_renders = render_all(&mgr, &s2.doc_id);
        assert_eq!(s1_renders.len(), 1);
        assert_eq!(s2_renders.len(), 2);
        assert_eq!(s1_renders[0].0, after_org[0].0, "split part 1 must match page 0");
        assert_eq!(s2_renders[0].0, after_org[1].0, "split part 2 page 0 must match page 1");
        assert_eq!(s2_renders[1].0, after_org[2].0, "split part 2 page 1 must match page 2");

        // 6. Extract pages [1, 2] to new tab -> matches pages 1..3
        let ext = mgr.extract_pages_to_doc(&doc_id, &[1, 2]).unwrap();
        let ext_renders = render_all(&mgr, &ext.doc_id);
        assert_eq!(ext_renders.len(), 2);
        assert_eq!(ext_renders[0].0, after_org[1].0);
        assert_eq!(ext_renders[1].0, after_org[2].0);

        // 7. Merge split parts back -> 3 pages matching after_org
        let merged_path = work_dir.join("merged.pdf");
        mgr.merge_files_to_pdf(
            &[
                MergeInput::Pdf { path: split_files[0].clone(), password: None },
                MergeInput::Pdf { path: split_files[1].clone(), password: None },
            ],
            None,
            merged_path.to_str().unwrap(),
        )
        .unwrap();
        let merged_info = mgr.open_pdf(merged_path.to_str().unwrap(), None).unwrap();
        let merged_renders = render_all(&mgr, &merged_info.doc_id);
        assert_eq!(merged_renders.len(), 3);
        for i in 0..3 {
            assert_eq!(
                merged_renders[i].0, after_org[i].0,
                "merged page {i} must match pre-split render"
            );
        }

        // 8. Compress -> preserves all 3 pages' text and rendered output
        let comp_res = mgr.compress_pdf(&merged_info.doc_id, CompressPreset::Balanced).unwrap();
        let comp_renders = render_all(&mgr, &comp_res.doc_info.doc_id);
        assert_eq!(comp_renders.len(), 3);
        for i in 0..3 {
            assert_eq!(
                comp_renders[i].0, after_org[i].0,
                "compressed vector/text page {i} must preserve rendered parity"
            );
        }

        // 9. N-Up (2x1 on landscape A4) -> 3 pages produce 2 sheets with expected text & visible pixels
        let nup_info = mgr
            .build_nup_to_doc(&doc_id, 2, 1, 842.0, 595.0, 20.0, 10.0, true)
            .unwrap();
        assert_eq!(nup_info.page_count, 2);
        let nup_renders = render_all(&mgr, &nup_info.doc_id);
        assert!(
            nup_renders[0].1.contains("Gamma") && nup_renders[0].1.contains("Edited Line"),
            "N-Up sheet 0 text mismatch: got {:?}",
            nup_renders[0].1
        );
        assert!(
            nup_renders[1].1.contains("Page 2 Beta"),
            "N-Up sheet 1 text mismatch: got {:?}",
            nup_renders[1].1
        );
        assert_ne!(nup_renders[0].0, nup_renders[1].0);

        // 10. Save -> reload matches in-memory renders byte-for-byte
        let save_path = work_dir.join("saved.pdf");
        let saved_info = mgr.save_doc(&doc_id, Some(save_path.to_str().unwrap())).unwrap();
        assert!(!saved_info.dirty);
        let reloaded = mgr.open_pdf(save_path.to_str().unwrap(), None).unwrap();
        let reloaded_renders = render_all(&mgr, &reloaded.doc_id);
        for i in 0..3 {
            assert_eq!(reloaded_renders[i].0, after_org[i].0, "saved & reloaded page {i} mismatch");
        }

        // 11. Save variant (flattened) -> 0 annotations remain, text & pages preserved, original file intact
        let variant_path = work_dir.join("saved_flat.pdf");
        mgr.save_doc_variant(
            &doc_id,
            variant_path.to_str().unwrap(),
            true,
            None,
            None,
        )
        .unwrap();
        let flat_info = mgr.open_pdf(variant_path.to_str().unwrap(), None).unwrap();
        assert_eq!(flat_info.page_count, 3);
        assert_eq!(mgr.list_page_annotations(&flat_info.doc_id, 2).unwrap().len(), 0);
        let flat_renders = render_all(&mgr, &flat_info.doc_id);
        assert!(flat_renders[0].1.contains("Page 3 Gamma"));
        assert!(flat_renders[1].1.contains("Edited Line"));
        assert!(flat_renders[2].1.contains("Page 2 Beta"));

        // 12. Undo ALL the way back -> every page's render & text MUST match original byte-for-byte!
        let mut cur = mgr.get_doc_info(&doc_id).unwrap();
        let mut undo_steps = 0;
        while cur.can_undo {
            cur = mgr.undo(&doc_id).unwrap();
            undo_steps += 1;
            assert!(undo_steps <= 20, "unexpected infinite undo loop");
        }
        assert!(undo_steps >= 5);
        assert!(!cur.can_undo && cur.can_redo);
        let after_undo_all = render_all(&mgr, &doc_id);
        assert_eq!(after_undo_all.len(), 3);
        for i in 0..3 {
            assert_eq!(
                after_undo_all[i].0, orig_renders[i].0,
                "after full undo, page {i} render MUST match original!"
            );
            assert_eq!(after_undo_all[i].1, orig_renders[i].1);
        }

        // 13. Redo ALL the way forward -> every page's render & text MUST match final state byte-for-byte!
        let mut redo_steps = 0;
        while cur.can_redo {
            cur = mgr.redo(&doc_id).unwrap();
            redo_steps += 1;
            assert!(redo_steps <= 20, "unexpected infinite redo loop");
        }
        assert_eq!(redo_steps, undo_steps);
        assert!(cur.can_undo && !cur.can_redo);
        let after_redo_all = render_all(&mgr, &doc_id);
        assert_eq!(after_redo_all.len(), 3);
        for i in 0..3 {
            assert_eq!(
                after_redo_all[i].0, after_org[i].0,
                "after full redo, page {i} render MUST match final pre-undo state!"
            );
            assert_eq!(after_redo_all[i].1, after_org[i].1);
        }

        let _ = std::fs::remove_dir_all(&work_dir);
    }

    #[test]
    fn test_l6_1_cfm_none_roundtrip_and_reapply_pdfium_verify() {
        use crate::types::{PdfMetadataUpdate, SignCertSource, SignPdfReq};
        use lopdf::encryption::crypt_filters::{CryptFilter, IdentityCryptFilter};
        use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions};
        use std::collections::BTreeMap;
        use std::sync::Arc;

        // Build a valid V4 PDF using `/CF << /NoneCF << /Type /CryptFilter /CFM /None >> >>`
        let plain = build_plain_text_and_image_pdf();
        let mut doc = Document::load_mem(&plain).unwrap();
        doc.version = "1.6".to_string();
        let mut cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
        cf.insert(b"NoneCF".to_vec(), Arc::new(IdentityCryptFilter));
        let state = EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: cf,
            stream_filter: b"NoneCF".to_vec(),
            string_filter: b"NoneCF".to_vec(),
            owner_password: "cfmNoneO",
            user_password: "cfmNoneU",
            permissions: Permissions::PRINTABLE | Permissions::COPYABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let enc_ref = doc.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        if let Ok(Object::Dictionary(ref mut cf_d)) =
            doc.get_dictionary_mut(enc_ref).unwrap().get_mut(b"CF")
        {
            if let Ok(Object::Dictionary(ref mut entry)) = cf_d.get_mut(b"NoneCF") {
                entry.set(b"CFM", Object::Name(b"None".to_vec()));
            }
        }
        let mut cfm_none_pdf = Vec::new();
        doc.save_to(&mut cfm_none_pdf).unwrap();

        // Confirm PDFium opens the valid ISO 32000-1 `/CFM /None` fixture cleanly
        crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(
                api,
                cfm_none_pdf.clone(),
                Some("cfmNoneU"),
            )?;
            assert!(d.is_encrypted());
            Ok(())
        })
        .expect("PDFium must open valid /CFM /None fixture");

        // 1. set_doc_metadata (uses reapply_protection) -> output MUST emit /CFM /None and reopen in PDFium!
        let mgr = DocumentManager::new();
        let info = mgr
            .open_detached_bytes(
                cfm_none_pdf.clone(),
                "cfm_none.pdf".into(),
                None,
                false,
                Some("cfmNoneU".into()),
            )
            .unwrap();
        mgr.set_doc_metadata(
            &info.doc_id,
            &PdfMetadataUpdate {
                title: "Updated CFM None".into(),
                author: String::new(),
                subject: String::new(),
                keywords: String::new(),
            },
        )
        .expect("L6.1: set_doc_metadata on /CFM /None PDF must succeed");
        let after_meta = mgr.get_raw_bytes(&info.doc_id).unwrap();
        let assert_cfm_none = |bytes: &[u8], stage: &str| {
            let probe = Document::load_mem(bytes).unwrap();
            let enc = probe.get_encrypted().unwrap();
            let cf = enc.get(b"CF").unwrap().as_dict().unwrap();
            let entry = cf.get(b"NoneCF").unwrap().as_dict().unwrap();
            let cfm = entry.get(b"CFM").unwrap().as_name().unwrap();
            assert_eq!(
                cfm,
                b"None",
                "L6.1 ({stage}): /Encrypt /CF /NoneCF /CFM MUST be /None (got /{})",
                String::from_utf8_lossy(cfm)
            );
        };
        assert_cfm_none(&after_meta, "set_doc_metadata");
        crate::pdfium_ffi::with_pdfium(|api| {
            assert!(
                crate::pdfium_ffi::OwnedDoc::from_bytes(api, after_meta.clone(), None).is_err(),
                "L6.1: reapplied PDF must still reject empty password"
            );
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(
                api,
                after_meta.clone(),
                Some("cfmNoneU"),
            )
            .expect("L6.1: PDFium must reopen reapplied /CFM /None PDF");
            assert!(d.is_encrypted());
            Ok(())
        })
        .unwrap();

        // 2. extract_pages_to_file (uses reapply_protection) -> file on disk must reopen cleanly
        let ext_path = std::env::temp_dir().join(format!(
            "rustpdf_l6_1_cfm_none_ext_{}.pdf",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&ext_path);
        mgr.extract_pages_to_file(&info.doc_id, &[0], ext_path.to_str().unwrap())
            .expect("L6.1: extract_pages_to_file on /CFM /None PDF must succeed");
        let ext_bytes = std::fs::read(&ext_path).unwrap();
        let _ = std::fs::remove_file(&ext_path);
        assert_cfm_none(&ext_bytes, "extract_pages_to_file");
        crate::pdfium_ffi::with_pdfium(|api| {
            let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, ext_bytes, Some("cfmNoneU"))
                .expect("L6.1: extracted /CFM /None PDF must open in PDFium");
            assert!(d.is_encrypted());
            Ok(())
        })
        .unwrap();

        // 3. sign_pdf (uses sign_pdf_bytes_with_protection) -> must emit /CFM /None and verify cleanly
        #[cfg(windows)]
        {
            let mgr2 = DocumentManager::new();
            let info2 = mgr2
                .open_detached_bytes(
                    cfm_none_pdf.clone(),
                    "cfm_none_sign.pdf".into(),
                    None,
                    false,
                    Some("cfmNoneU".into()),
                )
                .unwrap();
            mgr2.sign_pdf(
                &info2.doc_id,
                &SignPdfReq {
                    source: SignCertSource::SelfSigned {
                        common_name: "CFM None Signer".into(),
                    },
                    page_index: 0,
                    rect: NormRect { x: 0.1, y: 0.8, w: 0.3, h: 0.08 },
                    signer_label: "CFM None Signer".into(),
                    reason: String::new(),
                    location: String::new(),
                    stamp_png_bytes: None,
                },
            )
            .expect("L6.1: sign_pdf on /CFM /None PDF must succeed");
            let signed_bytes = mgr2.get_raw_bytes(&info2.doc_id).unwrap();
            assert_cfm_none(&signed_bytes, "sign_pdf");
            let sigs = mgr2.verify_pdf_signatures(&info2.doc_id).unwrap();
            assert_eq!(sigs.len(), 1);
            assert!(sigs[0].byte_range_valid && sigs[0].crypto_valid);
        }

        // 4. reapply_protection MUST fail if PDFium cannot reopen output with expected password
        {
            let mut bad_prot = crate::security::extract_protection(&cfm_none_pdf, Some("cfmNoneU"))
                .unwrap()
                .unwrap();
            bad_prot.verify_password = Some("WRONG_PASSWORD".into());
            assert!(
                crate::security::reapply_protection(&plain, &bad_prot).is_err(),
                "L6.1: reapply_protection must error when PDFium cannot reopen with expected password"
            );
        }
    }

    #[test]
    fn test_l6_2_50mb_owner_locked_fast_edit_and_o1_encrypt_p() {
        use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
        use lopdf::{
            dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions,
            SaveOptions, Stream,
        };
        use std::collections::BTreeMap;
        use std::sync::Arc;

        // Build a 50 MB PDF (uncompressed 50 MB Form XObject stream) and encrypt it owner-only
        let mut doc = Document::with_version("1.6");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let big_payload = vec![0x42u8; 50 * 1024 * 1024];
        let big_stream_id = doc.add_object(Object::Stream(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
            },
            big_payload,
        )));
        let cid = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 14 Tf 72 720 Td (50MB Owner-Locked PDF) Tj ET\n".to_vec(),
        ));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
                "XObject" => dictionary! { "BigForm" => big_stream_id },
            },
            "Contents" => cid,
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
        }));
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let fid = vec![0x5Au8; 16];
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(fid.clone(), lopdf::StringFormat::Hexadecimal),
                Object::String(fid, lopdf::StringFormat::Hexadecimal),
            ]),
        );

        let mut plain_50mb = Vec::with_capacity(51 * 1024 * 1024);
        doc.save_to(&mut plain_50mb).unwrap();

        let mut cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
        cf.insert(b"StdCF".to_vec(), Arc::new(Aes128CryptFilter));
        let state = EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: cf,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "Owner50MBPassword",
            user_password: "",
            permissions: Permissions::PRINTABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut owner_50mb = Vec::with_capacity(51 * 1024 * 1024);
        doc.save_to(&mut owner_50mb).unwrap();
        assert!(owner_50mb.len() >= 50 * 1024 * 1024);

        let mgr = DocumentManager::new();
        let info_plain = mgr.open_bytes("plain_50mb.pdf", plain_50mb).unwrap();
        let t_plain = std::time::Instant::now();
        mgr.add_page_annotation(
            &info_plain.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.2,
                y: 0.2,
                contents: "Plain 50MB note".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap();
        let plain_ms = t_plain.elapsed().as_millis();
        mgr.close_doc(&info_plain.doc_id);

        let owner_50mb_arc = Arc::new(owner_50mb.clone());
        // Measure 5129c35 baseline vs L6.2 verification overhead INSIDE the same `PDFIUM_LOCK`
        // acquisition so parallel test threads contesting `PDFIUM_LOCK` cannot skew the ratio.
        let (baseline_5129c35_owner_ms, verify_pdfium_ms, saved_for_p) = crate::with_pdfium(|api| {
            let t0 = std::time::Instant::now();
            let d = crate::pdfium_ffi::OwnedDoc::from_arc_bytes(
                api,
                Arc::clone(&owner_50mb_arc),
                None,
            )?;
            crate::annotations::add_page_annotation(
                api,
                &d,
                0,
                &crate::CreateAnnotationReq::Note {
                    x: 0.2,
                    y: 0.2,
                    contents: "Baseline 5129c35".into(),
                    color_rgba: [255, 220, 0, 255],
                },
            )?;
            let saved = Arc::new(d.save_to_bytes_full()?);
            let base_ms = t0.elapsed().as_millis();

            let tv = std::time::Instant::now();
            crate::security::verify_pdfium_saved_protection(
                api,
                true,
                false,
                Arc::clone(&saved),
                None,
            )?;
            let ver_ms = tv.elapsed().as_millis();
            Ok((base_ms, ver_ms, saved))
        })
        .unwrap();

        let t_p = std::time::Instant::now();
        let p_50mb = crate::security::extract_raw_encrypt_p(&owner_50mb);
        let p_saved = crate::security::extract_raw_encrypt_p(&saved_for_p);
        let extract_p_us = t_p.elapsed().as_micros();
        assert!(p_50mb.is_some(), "L6.2: O(1) /P parser must read 50 MB owner-locked PDF");
        assert_eq!(p_50mb, p_saved, "L6.2: /P must remain identical after PDFium save");

        let full_before = crate::security::LOPDF_ENCRYPT_P_FULL_PARSE_COUNT
            .load(std::sync::atomic::Ordering::Relaxed);
        let info_owner = mgr.open_bytes("owner_50mb.pdf", owner_50mb.clone()).unwrap();
        let t_owner = std::time::Instant::now();
        mgr.add_page_annotation(
            &info_owner.doc_id,
            0,
            &crate::CreateAnnotationReq::Note {
                x: 0.2,
                y: 0.2,
                contents: "Owner 50MB note".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .unwrap();
        let owner_ms = t_owner.elapsed().as_millis();
        mgr.close_doc(&info_owner.doc_id);
        let full_after = crate::security::LOPDF_ENCRYPT_P_FULL_PARSE_COUNT
            .load(std::sync::atomic::Ordering::Relaxed);
        let full_delta = full_after.saturating_sub(full_before);
        let l6_overhead_ms = verify_pdfium_ms + (extract_p_us / 1000);
        let overhead_pct = if baseline_5129c35_owner_ms > 0 {
            (l6_overhead_ms as f64 / baseline_5129c35_owner_ms as f64) * 100.0
        } else {
            0.0
        };
        println!(
            "L6_2_BENCH_50MB plain_ms={plain_ms} baseline_5129c35_owner_ms={baseline_5129c35_owner_ms} verify_pdfium_ms={verify_pdfium_ms} extract_p_us={extract_p_us} overhead_pct={overhead_pct:+.2}% owner_wall_ms={owner_ms} full_lopdf_parses={full_delta}"
        );
        assert_eq!(
            full_delta, 0,
            "L6.2: reading /Encrypt /P MUST NOT invoke full lopdf::Document::load_mem"
        );
        assert!(
            l6_overhead_ms <= (baseline_5129c35_owner_ms * 20 / 100).saturating_add(250),
            "L6.2: added verification overhead ({l6_overhead_ms}ms = verify {verify_pdfium_ms}ms + /P {}us) exceeded 20% of 5129c35 baseline ({baseline_5129c35_owner_ms}ms)",
            extract_p_us
        );

        // Verify verify_saved_encrypt_p rejects real /P mismatch and skips unreadable /P
        assert!(
            crate::security::verify_saved_encrypt_p(true, p_50mb, &owner_50mb).is_ok()
        );
        assert!(
            crate::security::verify_saved_encrypt_p(
                true,
                Some(p_50mb.unwrap().wrapping_add(4)),
                &owner_50mb
            )
            .is_err(),
            "L6.2: verify_saved_encrypt_p must reject changed /P"
        );
        assert!(
            crate::security::verify_saved_encrypt_p(true, p_50mb, b"unreadable").is_ok(),
            "L6.2: unreadable /P must skip only the /P comparison"
        );

        // Verify O(1) extract_raw_encrypt_p on classic xref, XRefStream, direct /Encrypt, BOM, indirect /P, garbage
        let small = build_plain_text_and_image_pdf();
        let enc_classic = crate::security::encrypt_pdf_bytes(&small, "u2", "o2").unwrap();
        let p_classic = crate::security::extract_raw_encrypt_p(&enc_classic)
            .expect("classic xref /P must parse");

        // XRefStream
        let mut d_xref = Document::load_mem(&enc_classic).unwrap();
        let mut enc_xrefstm = Vec::new();
        d_xref
            .save_with_options(
                &mut enc_xrefstm,
                SaveOptions::builder()
                    .use_object_streams(true)
                    .use_xref_streams(true)
                    .build(),
            )
            .unwrap();
        assert_eq!(
            crate::security::extract_raw_encrypt_p(&enc_xrefstm),
            Some(p_classic),
            "L6.2: XRefStream /P must match classic /P"
        );

        // UTF-8 BOM before %PDF-
        let mut enc_bom = vec![0xEF, 0xBB, 0xBF];
        enc_bom.extend_from_slice(&enc_xrefstm);
        assert_eq!(
            crate::security::extract_raw_encrypt_p(&enc_bom),
            Some(p_classic),
            "L6.2: BOM + XRefStream /P must match"
        );

        // Direct inline `/Encrypt <<...>>` in trailer
        let mut d_dir = Document::load_mem(&enc_classic).unwrap();
        let enc_ref = d_dir.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        let enc_dict = d_dir.get_dictionary(enc_ref).unwrap().clone();
        d_dir.trailer.set(b"Encrypt", Object::Dictionary(enc_dict));
        d_dir.objects.remove(&enc_ref);
        let mut enc_direct = Vec::new();
        d_dir
            .save_with_options(
                &mut enc_direct,
                SaveOptions::builder().use_xref_streams(false).build(),
            )
            .unwrap();
        assert_eq!(
            crate::security::extract_raw_encrypt_p(&enc_direct),
            Some(p_classic),
            "L6.2: direct inline /Encrypt /P must match"
        );

        // Indirect `/P N 0 R`
        let mut d_indp = Document::load_mem(&enc_classic).unwrap();
        let enc_ref2 = d_indp.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        let p_obj_id = d_indp.add_object(Object::Integer(p_classic as i64));
        d_indp
            .get_dictionary_mut(enc_ref2)
            .unwrap()
            .set(b"P", Object::Reference(p_obj_id));
        let mut enc_indp = Vec::new();
        d_indp.save_to(&mut enc_indp).unwrap();
        assert_eq!(
            crate::security::extract_raw_encrypt_p(&enc_indp),
            Some(p_classic),
            "L6.2: indirect /P reference must resolve"
        );

        // Unreadable bytes -> None (never panics or errors)
        assert_eq!(crate::security::extract_raw_encrypt_p(b"not a pdf"), None);
    }

    #[test]
    fn test_l6_3_unreadable_form_still_strips_properties_pattern_and_shading() {
        use lopdf::{dictionary, Document, Object, Stream};

        fn collect_all_bytes_in_pdf(bytes: &[u8]) -> Vec<u8> {
            let mut blob = bytes.to_vec();
            if let Ok(doc) = Document::load_mem(bytes) {
                for obj in doc.objects.values() {
                    if let Object::Stream(s) = obj {
                        blob.extend_from_slice(&s.content);
                        if let Ok(dec) = s.decompressed_content() {
                            blob.extend_from_slice(&dec);
                        }
                    }
                }
            }
            blob
        }

        // Helper: build an unreadable Form XObject lacking its own `/Resources` (inherits page
        // resources -> forces `collect_used_resources_and_marks` to return `None`), placed at
        // bottom-right outside any redaction box.
        let add_unreadable_form = |doc: &mut Document| {
            doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Form",
                    "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                    "Filter" => "BogusUnsupportedFilter",
                },
                b"UNREADABLE_FORM_PAYLOAD".to_vec(),
            )))
        };

        // --- Case A: `/Resources /Properties` ActualText/Alt/E must be stripped even when `used_info` is None ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let fm_bad = add_unreadable_form(&mut doc);
            let p0_id = doc.add_object(dictionary! {
                "MCID" => 0i64,
                "ActualText" => Object::string_literal("PROP_SECRET_ACTUAL_111"),
                "Alt" => Object::string_literal("PROP_SECRET_ALT_222"),
                "E" => Object::string_literal("PROP_SECRET_EXP_333"),
            });
            let p1_id = doc.add_object(dictionary! {
                "MCID" => 1i64,
                "ActualText" => Object::string_literal("PROP_KEEP_SAFE_444"),
            });
            let p2_id = doc.add_object(dictionary! {
                "ActualText" => Object::string_literal("PROP_NOMCID_SECRET_555"),
            });
            let cid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "q 1 0 0 1 520 40 cm /FmBad Do Q\n",
                    "/Span /P0 BDC BT /F1 16 Tf 72 720 Td (TOPSECRET) Tj ET EMC\n",
                    "/Span /P2 BDC BT /F1 16 Tf 72 680 Td (NOMCIDTXT) Tj ET EMC\n",
                    "/Span /P1 BDC BT /F1 16 Tf 72 200 Td (SAFETEXT) Tj ET EMC\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                    "XObject" => dictionary! { "FmBad" => fm_bad },
                    "Properties" => dictionary! {
                        "P0" => p0_id,
                        "P1" => p1_id,
                        "P2" => p2_id,
                    },
                },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l6_3_props.pdf", bytes).unwrap();
            // Redact top area covering y_pdf=670..750 => y_ui = (842-750)/842 .. (842-670)/842
            let rect = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 755.0) / 842.0,
                w: 220.0 / 595.0,
                h: 95.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[rect], [0, 0, 0, 255])
                .expect("L6.3 Case A: redaction with unreadable Form + /Properties must succeed");
            let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let all = collect_all_bytes_in_pdf(&out);
            for needle in [
                b"PROP_SECRET_ACTUAL_111".as_slice(),
                b"PROP_SECRET_ALT_222".as_slice(),
                b"PROP_SECRET_EXP_333".as_slice(),
                b"PROP_NOMCID_SECRET_555".as_slice(),
                b"TOPSECRET".as_slice(),
                b"NOMCIDTXT".as_slice(),
            ] {
                assert!(
                    !all.windows(needle.len()).any(|w| w == needle),
                    "L6.3 Case A: leaked secret {:?} in output PDF!",
                    String::from_utf8_lossy(needle)
                );
            }
            assert!(
                all.windows(b"PROP_KEEP_SAFE_444".len())
                    .any(|w| w == b"PROP_KEEP_SAFE_444"),
                "L6.3 Case A: untouched /Properties entry must survive"
            );
        }

        // --- Case B: Determinable `/Pattern` and `/Shading` must be removed even when `used_info` is None ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let fm_bad = add_unreadable_form(&mut doc);

            let pat_secret = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "Pattern",
                    "PatternType" => 1i64,
                    "PaintType" => 1i64,
                    "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 100.into(), 20.into()],
                    "XStep" => 100i64,
                    "YStep" => 20i64,
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                },
                b"BT /F1 10 Tf 2 4 Td (PATTERN_SECRET_777) Tj ET\n".to_vec(),
            )));
            let pat_keep = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "Pattern",
                    "PatternType" => 1i64,
                    "PaintType" => 1i64,
                    "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 100.into(), 20.into()],
                    "XStep" => 100i64,
                    "YStep" => 20i64,
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                },
                b"BT /F1 10 Tf 2 4 Td (PATTERN_KEEP_888) Tj ET\n".to_vec(),
            )));

            let sh_secret_fn = doc.add_object(dictionary! {
                "FunctionType" => 2i64,
                "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![Object::Real(0.1234), Object::Real(0.5678), Object::Real(0.9012)],
                "C1" => vec![Object::Real(0.9876), Object::Real(0.5432), Object::Real(0.1098)],
                "N" => 1i64,
                "CustomSecretMarker" => Object::string_literal("SHADING_SECRET_999"),
            });
            let sh_secret = doc.add_object(dictionary! {
                "ShadingType" => 2i64,
                "ColorSpace" => "DeviceRGB",
                "Coords" => vec![72.into(), 500.into(), 200.into(), 580.into()],
                "BBox" => vec![72.into(), 500.into(), 200.into(), 580.into()],
                "Function" => sh_secret_fn,
            });
            let sh_keep_fn = doc.add_object(dictionary! {
                "FunctionType" => 2i64,
                "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![Object::Real(0.1), Object::Real(0.2), Object::Real(0.3)],
                "C1" => vec![Object::Real(0.4), Object::Real(0.5), Object::Real(0.6)],
                "N" => 1i64,
                "CustomKeepMarker" => Object::string_literal("SHADING_KEEP_666"),
            });
            let sh_keep = doc.add_object(dictionary! {
                "ShadingType" => 2i64,
                "ColorSpace" => "DeviceRGB",
                "Coords" => vec![300.into(), 100.into(), 420.into(), 180.into()],
                "BBox" => vec![300.into(), 100.into(), 420.into(), 180.into()],
                "Function" => sh_keep_fn,
            });

            let c_keep = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "q 1 0 0 1 520 40 cm /FmBad Do Q\n",
                    "q /Pattern cs /PatKeep scn 72 100 128 80 re f Q\n",
                    "q 300 100 120 80 re W n /ShKeep sh Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let c_secret = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "q /Pattern cs /PatSecret scn 72 650 128 80 re f Q\n",
                    "q 72 500 128 80 re W n /ShSecret sh Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                    "XObject" => dictionary! { "FmBad" => fm_bad },
                    "Pattern" => dictionary! {
                        "PatSecret" => pat_secret,
                        "PatKeep" => pat_keep,
                    },
                    "Shading" => dictionary! {
                        "ShSecret" => sh_secret,
                        "ShKeep" => sh_keep,
                    },
                },
                "Contents" => vec![c_keep.into(), c_secret.into()],
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l6_3_pat_sh.pdf", bytes).unwrap();
            let r_pat = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 740.0) / 842.0,
                w: 155.0 / 595.0,
                h: 100.0 / 842.0,
            };
            let r_sh = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 590.0) / 842.0,
                w: 155.0 / 595.0,
                h: 100.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_pat, r_sh], [0, 0, 0, 255])
                .expect("L6.3 Case B: determinable /Pattern and /Shading must succeed");
            let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let all = collect_all_bytes_in_pdf(&out);
            assert!(
                !all.windows(b"PATTERN_SECRET_777".len())
                    .any(|w| w == b"PATTERN_SECRET_777"),
                "L6.3 Case B: redacted /Pattern stream leaked into output!"
            );
            assert!(
                !all.windows(b"SHADING_SECRET_999".len())
                    .any(|w| w == b"SHADING_SECRET_999"),
                "L6.3 Case B: redacted /Shading resource leaked into output!"
            );
            assert!(
                all.windows(b"PATTERN_KEEP_888".len())
                    .any(|w| w == b"PATTERN_KEEP_888"),
                "L6.3 Case B: surviving /PatKeep must remain"
            );
            assert!(
                all.windows(b"SHADING_KEEP_666".len())
                    .any(|w| w == b"SHADING_KEEP_666"),
                "L6.3 Case B: surviving /ShKeep must remain"
            );
        }

        // --- Case C: Undeterminable `/Pattern`/`/Shading` when page's own pre `/Contents` cannot be decoded ---
        // MUST return Err and leave session document bytes completely unchanged!
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let fm_bad = add_unreadable_form(&mut doc);
            let pat_secret = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "Pattern",
                    "PatternType" => 1i64,
                    "PaintType" => 1i64,
                    "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 100.into(), 20.into()],
                    "XStep" => 100i64,
                    "YStep" => 20i64,
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                },
                b"BT /F1 10 Tf 2 4 Td (UNDETERMINABLE_PAT_SECRET) Tj ET\n".to_vec(),
            )));
            let c1 = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "q 1 0 0 1 520 40 cm /FmBad Do Q\n",
                    "q /Pattern cs /PatSecret scn 72 650 128 80 re f Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            // Secondary content stream with an unsupported filter: PDFium ignores it during render,
            // while lopdf cannot decode the page's own pre-redaction `/Contents`.
            let c2_bad = doc.add_object(Object::Stream(Stream::new(
                dictionary! { "Filter" => "BogusUnsupportedFilter" },
                b"GARBAGE".to_vec(),
            )));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                    "XObject" => dictionary! { "FmBad" => fm_bad },
                    "Pattern" => dictionary! { "PatSecret" => pat_secret },
                },
                "Contents" => vec![c1.into(), c2_bad.into()],
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l6_3_undet.pdf", bytes.clone()).unwrap();
            let r_pat = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 740.0) / 842.0,
                w: 155.0 / 595.0,
                h: 100.0 / 842.0,
            };
            let res = mgr.apply_redactions(&info.doc_id, 0, &[r_pat], [0, 0, 0, 255]);
            assert!(
                res.is_err(),
                "L6.3 Case C: undeterminable /Pattern leak MUST return Err, got Ok"
            );
            assert_eq!(
                mgr.get_raw_bytes(&info.doc_id).unwrap(),
                bytes,
                "L6.3 Case C: failed redaction must leave original document unchanged"
            );
        }
    }

    #[test]
    fn test_l6_4_shared_image_isolation_all_three_cases() {
        use lopdf::{dictionary, Document, Object, Stream};

        fn sample_rgb_at_pdf(
            mgr: &DocumentManager,
            doc_id: &str,
            page_idx: usize,
            pdf_x: f32,
            pdf_y: f32,
            page_w: f32,
            page_h: f32,
        ) -> (u8, u8, u8) {
            let bytes = mgr.get_raw_bytes(doc_id).unwrap();
            let (w, h, bgra) = crate::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes, None)?;
                crate::render::render_page_bgra(api, &d, page_idx, 1.0, 16384)
            })
            .unwrap();
            let px = ((pdf_x / page_w) * w as f32)
                .round()
                .clamp(0.0, (w - 1) as f32) as usize;
            let py = (((page_h - pdf_y) / page_h) * h as f32)
                .round()
                .clamp(0.0, (h - 1) as f32) as usize;
            let off = (py * w as usize + px) * 4;
            (bgra[off + 2], bgra[off + 1], bgra[off])
        }

        // --- Case 1: Same page, clipped image AND transparent (/SMask) image each drawn TWICE ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();

            // 40x40 solid red image for clipped draw
            let mut red_px = Vec::with_capacity(40 * 40 * 3);
            for _ in 0..(40 * 40) {
                red_px.extend_from_slice(&[220u8, 30, 30]);
            }
            let im_clip = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 40i64, "Height" => 40i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                red_px,
            )));

            // 40x40 solid green image + SMask (left half opaque 255, right half transparent 0)
            let mut green_px = Vec::with_capacity(40 * 40 * 3);
            let mut alpha_px = Vec::with_capacity(40 * 40);
            for _y in 0..40 {
                for x in 0..40 {
                    green_px.extend_from_slice(&[20u8, 190, 40]);
                    alpha_px.push(if x < 20 { 255u8 } else { 0u8 });
                }
            }
            let smask_id = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 40i64, "Height" => 40i64,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
                },
                alpha_px,
            )));
            let im_alpha = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 40i64, "Height" => 40i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                    "SMask" => smask_id,
                },
                green_px,
            )));

            let cid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    // Separate yellow backdrops behind the non-redacted right halves of both SMask
                    // draws (disjoint from the redaction box [50..100, 200..250]) to verify alpha survives
                    "q 1 1 0 rg 105 200 50 100 re f Q\n",
                    "q 1 1 0 rg 345 195 110 110 re f Q\n",
                    // Clipped image draw #1 at [50..150, 600..700], clipped to [65..135, 615..685]
                    "q 65 615 70 70 re W n 100 0 0 100 50 600 cm /ImClip Do Q\n",
                    // Clipped image draw #2 at [350..450, 600..700], clipped to [365..435, 615..685]
                    "q 365 615 70 70 re W n 100 0 0 100 350 600 cm /ImClip Do Q\n",
                    // Transparent SMask image draw #1 at [50..150, 200..300]
                    "q 100 0 0 100 50 200 cm /ImAlpha Do Q\n",
                    // Transparent SMask image draw #2 at [350..450, 200..300]
                    "q 100 0 0 100 350 200 cm /ImAlpha Do Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "XObject" => dictionary! {
                        "ImClip" => im_clip,
                        "ImAlpha" => im_alpha,
                    },
                },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l6_4_case1.pdf", bytes).unwrap();
            // Redact bottom-left quadrant of draw #1 of ImClip [50..100, 600..650]
            // and bottom-left quadrant of draw #1 of ImAlpha [50..100, 200..250]
            let r_clip = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 650.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            let r_alpha = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 250.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_clip, r_alpha], [0, 0, 0, 255])
                .expect("L6.4 Case 1 redaction must succeed");

            // Draw #2 of ImClip at corresponding quadrant (380, 630) MUST stay bright red, NOT blackened!
            let (r2, g2, b2) = sample_rgb_at_pdf(&mgr, &info.doc_id, 0, 380.0, 630.0, 595.0, 842.0);
            assert!(
                r2 > 180 && g2 < 80 && b2 < 80,
                "L6.4 Case 1: clipped draw #2 was blackened! rgb=({r2},{g2},{b2})"
            );
            // Draw #1 of ImClip outside its clip path (145, 695) MUST stay white (clip preserved!)
            let (cw_r, cw_g, cw_b) =
                sample_rgb_at_pdf(&mgr, &info.doc_id, 0, 145.0, 695.0, 595.0, 842.0);
            assert!(
                cw_r > 240 && cw_g > 240 && cw_b > 240,
                "L6.4 Case 1: clip path on draw #1 was lost! rgb=({cw_r},{cw_g},{cw_b})"
            );
            // Draw #2 of ImAlpha at opaque left quadrant (375, 225) MUST stay bright green, NOT blackened!
            let (ar, ag, ab) = sample_rgb_at_pdf(&mgr, &info.doc_id, 0, 375.0, 225.0, 595.0, 842.0);
            assert!(
                ag > 150 && ar < 80 && ab < 80,
                "L6.4 Case 1: SMask draw #2 was blackened! rgb=({ar},{ag},{ab})"
            );
            // Draw #2 of ImAlpha at transparent right half (425, 275) MUST show yellow backdrop!
            let (yr, yg, yb) = sample_rgb_at_pdf(&mgr, &info.doc_id, 0, 425.0, 275.0, 595.0, 842.0);
            assert!(
                yr > 220 && yg > 220 && yb < 50,
                "L6.4 Case 1: SMask draw #2 lost transparency! rgb=({yr},{yg},{yb})"
            );
            // Draw #1 of ImAlpha at transparent top-right half (125, 275) MUST still show yellow backdrop!
            let (y1r, y1g, y1b) =
                sample_rgb_at_pdf(&mgr, &info.doc_id, 0, 125.0, 275.0, 595.0, 842.0);
            assert!(
                y1r > 220 && y1g > 220 && y1b < 50,
                "L6.4 Case 1: SMask draw #1 lost transparency outside redaction! rgb=({y1r},{y1g},{y1b})"
            );
        }

        // --- Case 2: Single-page PDF sharing an image between top-level page and a Form XObject ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let mut blue_px = Vec::with_capacity(40 * 40 * 3);
            for _ in 0..(40 * 40) {
                blue_px.extend_from_slice(&[20u8, 80, 230]);
            }
            let shared_im = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 40i64, "Height" => 40i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                blue_px,
            )));
            let form_id = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
                    "Resources" => dictionary! {
                        "XObject" => dictionary! { "Im0" => shared_im },
                    },
                },
                b"q 100 0 0 100 0 0 cm /Im0 Do Q\n".to_vec(),
            )));
            let cid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    // Top-level clipped draw at [50..150, 500..600]
                    "q 55 505 90 90 re W n 100 0 0 100 50 500 cm /Im0 Do Q\n",
                    // Form XObject draw at [300..400, 500..600] sharing the same Image object
                    "q 1 0 0 1 300 500 cm /Fm0 Do Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "XObject" => dictionary! {
                        "Im0" => shared_im,
                        "Fm0" => form_id,
                    },
                },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l6_4_case2.pdf", bytes).unwrap();
            let r_top = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 550.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_top], [0, 0, 0, 255])
                .expect("L6.4 Case 2 redaction must succeed");

            // Image inside /Fm0 at corresponding bottom-left quadrant (325, 525) MUST stay blue!
            let (r, g, b) = sample_rgb_at_pdf(&mgr, &info.doc_id, 0, 325.0, 525.0, 595.0, 842.0);
            assert!(
                b > 180 && r < 60 && g < 120,
                "L6.4 Case 2: single-page Form XObject image was blackened! rgb=({r},{g},{b})"
            );
        }

        // --- Case 3: Multi-page PDF with minor xref defect (lopdf::Document::load_mem fails, PDFium opens) ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let mut purple_px = Vec::with_capacity(40 * 40 * 3);
            for _ in 0..(40 * 40) {
                purple_px.extend_from_slice(&[170u8, 40, 220]);
            }
            let shared_im = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 40i64, "Height" => 40i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                purple_px,
            )));
            let c1 = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 55 505 90 90 re W n 100 0 0 100 50 500 cm /Im0 Do Q\n".to_vec(),
            ));
            let c2 = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 100 0 0 100 50 500 cm /Im0 Do Q\n".to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => shared_im } },
                "Contents" => c1,
            });
            let p2 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => shared_im } },
                "Contents" => c2,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut raw_pdf = Vec::new();
            doc.save_with_options(
                &mut raw_pdf,
                lopdf::SaveOptions::builder()
                    .use_xref_streams(true)
                    .build(),
            )
            .unwrap();
            // Inject an unsupported `/Filter/BogusXRef` into the XRef stream dictionary so
            // `lopdf::Document::load_mem` fails to decode the xref stream while PDFium cleanly
            // falls back to rebuilding xref and opens both pages!
            // Put every indirect object header inline after `endobj ` (not at start-of-line) and
            // corrupt `startxref` -> lopdf fails both xref resolution and line-start object scan,
            // while PDFium parses all inline objects cleanly and rebuilds the xref!
            let sx_pos = raw_pdf
                .windows(9)
                .rposition(|w| w == b"startxref")
                .expect("expected startxref");
            let mut body = raw_pdf[..sx_pos].to_vec();
            // Replace `endobj\n` / `endobj\r\n` with `endobj ` and drop newline after `%PDF-1.5`
            let mut broken_bytes = Vec::with_capacity(body.len() + 32);
            let mut i = 0usize;
            while i < body.len() {
                if i == 0 && body.starts_with(b"%PDF-1.5\n") {
                    broken_bytes.extend_from_slice(b"%PDF-1.5 ");
                    i += 9;
                } else if body[i..].starts_with(b"endobj\n") {
                    broken_bytes.extend_from_slice(b"endobj ");
                    i += 7;
                } else if body[i..].starts_with(b"endobj\r\n") {
                    broken_bytes.extend_from_slice(b"endobj ");
                    i += 8;
                } else {
                    broken_bytes.push(body[i]);
                    i += 1;
                }
            }
            broken_bytes.extend_from_slice(b"\nstartxref\n99999999\n%%EOF\n");
            let _ = &mut body;
            assert!(
                Document::load_mem(&broken_bytes).is_err(),
                "L6.4 Case 3 setup: expected lopdf::Document::load_mem to reject inline-object broken xref PDF"
            );

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l6_4_case3.pdf", broken_bytes).unwrap();
            assert_eq!(info.page_count, 2);
            let r_p1 = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 550.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_p1], [0, 0, 0, 255])
                .expect("L6.4 Case 3 redaction must succeed");

            // Page 2 at (75, 525) MUST stay purple, NOT blackened!
            let (r, g, b) = sample_rgb_at_pdf(&mgr, &info.doc_id, 1, 75.0, 525.0, 595.0, 842.0);
            assert!(
                r > 130 && b > 170 && g < 80,
                "L6.4 Case 3: page 2 shared image was blackened when lopdf failed initial load! rgb=({r},{g},{b})"
            );
        }
    }

    #[test]
    fn test_l6_minor1_same_annot_rect_integer_vs_real() {
        use crate::types::{SignCertSource, SignPdfReq};
        use lopdf::{dictionary, Document, Object, Stream, StringFormat};

        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let cid = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 14 Tf 72 720 Td (Signed Contract Text) Tj ET\n".to_vec(),
        ));
        let page_id = doc.new_object_id();
        // Existing /FT /Tx widget with INTEGER `/Rect [72 500 250 525]`
        let tx_widget_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "T" => Object::String(b"FullName".to_vec(), StringFormat::Literal),
            "V" => Object::String(b"".to_vec(), StringFormat::Literal),
            "Rect" => vec![72.into(), 500.into(), 250.into(), 525.into()],
            "P" => page_id,
            "F" => 4i64,
        });
        doc.objects.insert(
            page_id,
            Object::Dictionary(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                "Contents" => cid,
                "Annots" => vec![tx_widget_id.into()],
            }),
        );
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }),
        );
        let acro_id = doc.add_object(dictionary! {
            "Fields" => vec![tx_widget_id.into()],
        });
        let root_id = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro_id,
        });
        doc.trailer.set(b"Root", root_id);
        let mut base_pdf = Vec::new();
        doc.save_to(&mut base_pdf).unwrap();

        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("l6_m1.pdf", base_pdf).unwrap();
        mgr.sign_pdf(
            &info.doc_id,
            &SignPdfReq {
                source: SignCertSource::SelfSigned {
                    common_name: "Signer M1".into(),
                },
                page_index: 0,
                rect: NormRect { x: 0.08, y: 0.80, w: 0.30, h: 0.08 },
                signer_label: "Signer M1".into(),
                reason: "Approve".into(),
                location: "VN".into(),
                stamp_png_bytes: None,
            },
        )
        .unwrap();
        let signed1 = mgr.get_raw_bytes(&info.doc_id).unwrap();

        // Incremental update fills `/FT /Tx` and rewrites `/Rect` as REAL `[72.0 500.0 250.0 525.0]`
        let prev = Document::load_mem(&signed1).unwrap();
        let mut inc = lopdf::IncrementalDocument::create_from(signed1.clone(), prev);
        inc.opt_clone_object_to_new_document(tx_widget_id).unwrap();
        let wd = inc.new_document.get_dictionary_mut(tx_widget_id).unwrap();
        wd.set(b"V", Object::String(b"Nguyen Van A".to_vec(), StringFormat::Literal));
        wd.set(
            b"Rect",
            Object::Array(vec![
                Object::Real(72.0),
                Object::Real(500.0),
                Object::Real(250.0),
                Object::Real(525.0),
            ]),
        );
        let mut filled = Vec::new();
        inc.save_to(&mut filled).unwrap();

        let mgr2 = DocumentManager::new();
        let info2 = mgr2.open_bytes("l6_m1_filled.pdf", filled).unwrap();
        let sigs = mgr2.verify_pdf_signatures(&info2.doc_id).unwrap();
        assert_eq!(sigs.len(), 1);
        assert_eq!(
            sigs[0].subsequent_changes, "unsigned_updates",
            "L6 Minor 1: filling existing form field with identical numeric /Rect (Int -> Real) must NOT be flagged as content_modified (got {:?})",
            sigs[0]
        );
    }

    #[test]
    fn test_l7_1_shared_contents_duplicate_stream_and_three_page_isolation() {
        use lopdf::{dictionary, Document, Object, Stream};

        fn render_page_exact(mgr: &DocumentManager, doc_id: &str, page_idx: usize) -> (u32, u32, Vec<u8>) {
            let bytes = mgr.get_raw_bytes(doc_id).unwrap();
            crate::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, bytes, None)?;
                crate::render::render_page_bgra(api, &d, page_idx, 1.0, 16384)
            })
            .unwrap()
        }

        fn make_solid_rgb(w: usize, h: usize, rgb: [u8; 3]) -> Vec<u8> {
            let mut out = Vec::with_capacity(w * h * 3);
            for _ in 0..(w * h) {
                out.extend_from_slice(&rgb);
            }
            out
        }

        // --- (1a) Two pages sharing content stream `5 0 R` that draws `/Im1` twice ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let im1 = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                make_solid_rgb(32, 32, [220, 40, 40]),
            )));
            let im2 = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                make_solid_rgb(32, 32, [30, 90, 220]),
            )));
            // Shared content stream drawing clipped `/Im1` twice
            let shared_c = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "q 55 605 90 90 re W n 100 0 0 100 50 600 cm /Im1 Do Q\n",
                    "q 355 605 90 90 re W n 100 0 0 100 350 600 cm /Im1 Do Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let c_p1_extra = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 100 0 0 100 50 200 cm /Im2 Do Q\n".to_vec(),
            ));
            let c_p2_extra = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 100 0 0 100 350 200 cm /Im2 Do Q\n".to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "XObject" => dictionary! { "Im1" => im1, "Im2" => im2 },
                },
                "Contents" => vec![shared_c.into(), c_p1_extra.into()],
            });
            let p2 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "XObject" => dictionary! { "Im1" => im1, "Im2" => im2 },
                },
                "Contents" => vec![shared_c.into(), c_p2_extra.into()],
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_1a.pdf", bytes).unwrap();
            let p2_before = render_page_exact(&mgr, &info.doc_id, 1);

            // Redact BOTH over `/Im2` (in `c_p1_extra`) AND over draw #1 of `/Im1` (in `shared_c`) on page 1
            let r_im2 = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 260.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            let r_im1 = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 650.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_im2, r_im1], [0, 0, 0, 255])
                .expect("L7.1a redaction must succeed");

            let p2_after = render_page_exact(&mgr, &info.doc_id, 1);
            assert!(
                p2_before == p2_after,
                "L7.1a: page 2 sharing content stream `5 0 R` MUST remain pixel-identical!"
            );
        }

        // --- (1b) Same page repeating `/Contents [5 0 R 5 0 R]` via an indirect shared array ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let im1 = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                make_solid_rgb(32, 32, [220, 30, 30]),
            )));
            // Draws clipped `/Im1` at [50..150, 500..600], then shifts CTM +250pt right so a 2nd
            // invocation of the SAME stream draws `/Im1` at [300..400, 500..600].
            let dup_c = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 55 505 90 90 re W n 100 0 0 100 50 500 cm /Im1 Do Q 1 0 0 1 250 0 cm\n"
                    .to_vec(),
            ));
            let shared_contents_arr =
                doc.add_object(Object::Array(vec![dup_c.into(), dup_c.into()]));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => im1 } },
                "Contents" => shared_contents_arr,
            });
            let p2 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => im1 } },
                "Contents" => shared_contents_arr,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_1b.pdf", bytes).unwrap();
            let p2_before = render_page_exact(&mgr, &info.doc_id, 1);

            // Redact bottom-left quadrant of draw #1 on page 1: [50..100, 500..550]
            let r1 = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 550.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r1], [0, 0, 0, 255])
                .expect("L7.1b redaction on /Contents [5 0 R 5 0 R] must succeed");

            // Draw #2 on page 1 at (325, 525) MUST stay bright red (NOT blackened)!
            let (w1, h1, bgra1) = render_page_exact(&mgr, &info.doc_id, 0);
            let px = ((325.0 / 595.0) * w1 as f32).round() as usize;
            let py = (((842.0 - 525.0) / 842.0) * h1 as f32).round() as usize;
            let off = (py * w1 as usize + px) * 4;
            let (r, g, b) = (bgra1[off + 2], bgra1[off + 1], bgra1[off]);
            assert!(
                r > 180 && g < 80 && b < 80,
                "L7.1b: 2nd draw in /Contents [5 0 R 5 0 R] was blackened! rgb=({r},{g},{b})"
            );

            // Page 2 sharing the indirect `/Contents` array MUST remain pixel-identical!
            let p2_after = render_page_exact(&mgr, &info.doc_id, 1);
            assert!(
                p2_before == p2_after,
                "L7.1b: page 2 sharing indirect /Contents [5 0 R 5 0 R] array changed!"
            );
        }

        // --- (1c) Full 3-page shared-everything test: redact page 2 -> pages 1 & 3 pixel-identical & text unchanged ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();

            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let shared_font_dict = doc.add_object(dictionary! { "F1" => font_id });

            // Shared /SMask used BOTH by `im_shared` (drawn twice) AND by two distinct images (`im_a`, `im_b`)
            let mut alpha_px = Vec::with_capacity(32 * 32);
            for _y in 0..32 {
                for x in 0..32 {
                    alpha_px.push(if x < 16 { 255u8 } else { 80u8 });
                }
            }
            let shared_smask = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
                },
                alpha_px,
            )));
            let im_shared = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                    "SMask" => shared_smask,
                },
                make_solid_rgb(32, 32, [20, 180, 60]),
            )));
            // Distinct Image XObject sharing `shared_smask` with `im_shared`
            let im_mask_only = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                    "SMask" => shared_smask,
                },
                make_solid_rgb(32, 32, [230, 120, 20]),
            )));
            // Shared Form XObject referencing `im_shared`
            let fm_shared = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 80.into(), 80.into()],
                    "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => im_shared } },
                },
                b"q 80 0 0 80 0 0 cm /Im0 Do Q\n".to_vec(),
            )));
            let shared_xobj_dict = doc.add_object(dictionary! {
                "ImShared" => im_shared,
                "ImMaskOnly" => im_mask_only,
                "FmShared" => fm_shared,
            });

            // Shared indirect `/Properties` dict + indirect property entry
            let prop_entry_id = doc.add_object(dictionary! {
                "MCID" => 0i64,
                "ActualText" => Object::string_literal("SHARED_PROP_SECRET_XYZ"),
            });
            let shared_props_dict = doc.add_object(dictionary! { "P0" => prop_entry_id });

            // Shared indirect `/Pattern` and `/Shading` dicts
            let pat_id = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "Pattern", "PatternType" => 1i64, "PaintType" => 1i64, "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 60.into(), 20.into()],
                    "XStep" => 60i64, "YStep" => 20i64,
                    "Resources" => dictionary! { "Font" => shared_font_dict },
                },
                b"BT /F1 10 Tf 2 4 Td (PAT_SHARED) Tj ET\n".to_vec(),
            )));
            let shared_pat_dict = doc.add_object(dictionary! { "Pat1" => pat_id });

            let sh_fn = doc.add_object(dictionary! {
                "FunctionType" => 2i64, "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![1.into(), 0.into(), 0.into()],
                "C1" => vec![0.into(), 0.into(), 1.into()],
                "N" => 1i64,
            });
            let sh_id = doc.add_object(dictionary! {
                "ShadingType" => 2i64, "ColorSpace" => "DeviceRGB",
                "Coords" => vec![50.into(), 320.into(), 150.into(), 380.into()],
                "BBox" => vec![50.into(), 320.into(), 150.into(), 380.into()],
                "Function" => sh_fn,
            });
            let shared_sh_dict = doc.add_object(dictionary! { "Sh1" => sh_id });

            // Indirect `/Resources` inherited from `/Pages` by ALL 3 pages!
            let shared_res_id = doc.add_object(dictionary! {
                "Font" => shared_font_dict,
                "XObject" => shared_xobj_dict,
                "Properties" => shared_props_dict,
                "Pattern" => shared_pat_dict,
                "Shading" => shared_sh_dict,
            });

            // Shared `/Contents` indirect array + shared streams used by ALL 3 pages
            let c_top = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "/Span /P0 BDC BT /F1 14 Tf 50 760 Td (Shared Top Secret Line) Tj ET EMC\n",
                    "q 55 605 70 70 re W n 80 0 0 80 50 600 cm /ImShared Do Q\n",
                    "q 355 605 70 70 re W n 80 0 0 80 350 600 cm /ImShared Do Q\n",
                    "q 80 0 0 80 200 600 cm /ImMaskOnly Do Q\n",
                    "q 1 0 0 1 460 600 cm /FmShared Do Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let c_mid = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "q /Pattern cs /Pat1 scn 50 440 100 50 re f Q\n",
                    "q 50 320 100 60 re W n /Sh1 sh Q\n",
                    "BT /F1 14 Tf 50 120 Td (Shared Footer Safe Text) Tj ET\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let shared_contents_arr = doc.add_object(Object::Array(vec![c_top.into(), c_mid.into()]));

            // Shared indirect `/Annots` array + shared annotation with `/AP`
            let annot_ap = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 60.into(), 30.into()],
                },
                b"1 0.8 0 rg 0 0 60 30 re f\n".to_vec(),
            )));
            let shared_annot = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Stamp",
                "Rect" => vec![50.into(), 520.into(), 110.into(), 550.into()],
                "Contents" => Object::string_literal("Shared Stamp Note"),
                "AP" => dictionary! { "N" => annot_ap },
            });
            let shared_annots_arr = doc.add_object(Object::Array(vec![shared_annot.into()]));

            // Shared `/Thumb` image stream
            let shared_thumb = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 4i64, "Height" => 4i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                make_solid_rgb(4, 4, [100, 100, 100]),
            )));

            // 3 pages inheriting `/Resources` from `/Pages` and sharing `/Contents`, `/Annots`, `/Thumb`
            let mut kids = Vec::new();
            for _ in 0..3 {
                let pid = doc.add_object(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Contents" => shared_contents_arr,
                    "Annots" => shared_annots_arr,
                    "Thumb" => shared_thumb,
                });
                kids.push(pid.into());
            }
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Resources" => shared_res_id,
                "Kids" => kids,
                "Count" => 3,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_1c_3pages.pdf", bytes).unwrap();
            assert_eq!(info.page_count, 3);

            let p1_before = render_page_exact(&mgr, &info.doc_id, 0);
            let p3_before = render_page_exact(&mgr, &info.doc_id, 2);
            let t1_before = mgr.extract_page_text(&info.doc_id, 0).unwrap();
            let t3_before = mgr.extract_page_text(&info.doc_id, 2).unwrap();

            // Redact page 2 (index 1): text+Properties, draw #1 of ImShared, ImMaskOnly, Annot, Pattern, Shading
            let rects = vec![
                // Top text y=750..785
                NormRect { x: 40.0 / 595.0, y: (842.0 - 785.0) / 842.0, w: 260.0 / 595.0, h: 40.0 / 842.0 },
                // Draw #1 of ImShared + ImMaskOnly y=600..685, x=45..285 (leaves draw #2 at x=350 and FmShared at x=460)
                NormRect { x: 45.0 / 595.0, y: (842.0 - 685.0) / 842.0, w: 240.0 / 595.0, h: 85.0 / 842.0 },
                // Stamp annot y=515..555
                NormRect { x: 45.0 / 595.0, y: (842.0 - 555.0) / 842.0, w: 75.0 / 595.0, h: 40.0 / 842.0 },
                // Pattern + Shading y=315..495
                NormRect { x: 45.0 / 595.0, y: (842.0 - 495.0) / 842.0, w: 120.0 / 595.0, h: 180.0 / 842.0 },
            ];
            mgr.apply_redactions(&info.doc_id, 1, &rects, [0, 0, 0, 255])
                .expect("L7.1c: redacting page 2 of 3-page shared-everything doc must succeed");

            let p1_after = render_page_exact(&mgr, &info.doc_id, 0);
            let p3_after = render_page_exact(&mgr, &info.doc_id, 2);
            let t1_after = mgr.extract_page_text(&info.doc_id, 0).unwrap();
            let t3_after = mgr.extract_page_text(&info.doc_id, 2).unwrap();

            assert!(p1_before == p1_after, "L7.1c: page 1 render changed after redacting page 2!");
            assert!(p3_before == p3_after, "L7.1c: page 3 render changed after redacting page 2!");
            assert_eq!(t1_before, t1_after, "L7.1c: page 1 text changed after redacting page 2!");
            assert_eq!(t3_before, t3_after, "L7.1c: page 3 text changed after redacting page 2!");

            // Page 2's own text must have redacted top line and kept footer
            let t2_after = mgr.extract_page_text(&info.doc_id, 1).unwrap();
            assert!(!t2_after.contains("Shared Top Secret Line"), "L7.1c: page 2 secret text survived!");
            assert!(t2_after.contains("Shared Footer Safe Text"), "L7.1c: page 2 footer lost!");

            // Page 2 lost `/Thumb`, while pages 1 & 3 kept `/Thumb`
            let out_doc = Document::load_mem(&mgr.get_raw_bytes(&info.doc_id).unwrap()).unwrap();
            let out_pages = out_doc.get_pages();
            assert!(out_doc.get_dictionary(out_pages[&1]).unwrap().has(b"Thumb"));
            assert!(!out_doc.get_dictionary(out_pages[&2]).unwrap().has(b"Thumb"));
            assert!(out_doc.get_dictionary(out_pages[&3]).unwrap().has(b"Thumb"));
        }
    }

    #[test]
    fn test_l7_2_only_split_overlapping_multi_draw_images() {
        use lopdf::{dictionary, Document, Object, Stream};

        let make_rgb = |w: usize, h: usize, rgb: [u8; 3]| -> Vec<u8> {
            let mut v = Vec::with_capacity(w * h * 3);
            for _ in 0..(w * h) {
                v.extend_from_slice(&rgb);
            }
            v
        };

        // --- (2a) Image A overlapped (drawn once), Image B untouched (drawn 6 times) ---
        // Must NOT patch `/Contents`, must NOT clone Image B, and must run 0 render-verify passes!
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let im_a_bytes = make_rgb(32, 32, [220, 30, 30]);
            let im_b_bytes = make_rgb(32, 32, [20, 120, 230]);
            let im_a = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                im_a_bytes,
            )));
            let im_b = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                im_b_bytes.clone(),
            )));
            let mut cs = String::from("q 80 0 0 80 50 700 cm /ImA Do Q\n");
            for i in 0..6 {
                let x = 50 + i * 80;
                cs.push_str(&format!("q 40 0 0 40 {x} 100 cm /ImB Do Q\n"));
            }
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), cs.into_bytes()));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "XObject" => dictionary! { "ImA" => im_a, "ImB" => im_b },
                },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_2a.pdf", bytes).unwrap();
            let before_verifies =
                crate::redact::SAME_PAGE_SPLIT_RENDER_VERIFY_COUNT.with(|c| c.get());
            // Redact ONLY over Image A [50..130, 700..780]
            let r_a = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 750.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_a], [0, 0, 0, 255])
                .expect("L7.2a redaction must succeed");
            let after_verifies =
                crate::redact::SAME_PAGE_SPLIT_RENDER_VERIFY_COUNT.with(|c| c.get());
            assert_eq!(
                after_verifies - before_verifies,
                0,
                "L7.2a: must NOT run pre-redaction render-verify when no multi-draw image is overlapped!"
            );

            let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let out_doc = Document::load_mem(&out).unwrap();
            let im_b_copies = out_doc
                .objects
                .values()
                .filter(|o| {
                    o.as_stream().ok().is_some_and(|s| {
                        s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok()
                            == Some(b"Image".as_slice())
                            && s.decompressed_content()
                                .unwrap_or_else(|_| s.content.clone())
                                == im_b_bytes
                    })
                })
                .count();
            assert_eq!(
                im_b_copies, 1,
                "L7.2a: untouched multi-draw Image B must NOT be duplicated (found {im_b_copies} copies)!"
            );
        }

        // --- (2b) Image A overlapped (drawn TWICE with clip) + Image B untouched (drawn 5 times) ---
        // Must split ONLY Image A (preventing blackening leak on A's 2nd draw) and keep Image B at 1 copy!
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let im_a_bytes = make_rgb(32, 32, [220, 30, 30]);
            let im_b_bytes = make_rgb(32, 32, [20, 120, 230]);
            let im_a = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                im_a_bytes,
            )));
            let im_b = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 32i64, "Height" => 32i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
                },
                im_b_bytes.clone(),
            )));
            let mut cs = String::from(
                "q 55 605 90 90 re W n 100 0 0 100 50 600 cm /ImA Do Q\n\
                 q 355 605 90 90 re W n 100 0 0 100 350 600 cm /ImA Do Q\n",
            );
            for i in 0..5 {
                let x = 50 + i * 90;
                cs.push_str(&format!("q 40 0 0 40 {x} 100 cm /ImB Do Q\n"));
            }
            let cid = doc.add_object(Stream::new(lopdf::Dictionary::new(), cs.into_bytes()));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "XObject" => dictionary! { "ImA" => im_a, "ImB" => im_b },
                },
                "Contents" => cid,
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_2b.pdf", bytes).unwrap();
            let before_verifies =
                crate::redact::SAME_PAGE_SPLIT_RENDER_VERIFY_COUNT.with(|c| c.get());
            let r_a1 = NormRect {
                x: 50.0 / 595.0,
                y: (842.0 - 650.0) / 842.0,
                w: 50.0 / 595.0,
                h: 50.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_a1], [0, 0, 0, 255])
                .expect("L7.2b redaction must succeed");
            let after_verifies =
                crate::redact::SAME_PAGE_SPLIT_RENDER_VERIFY_COUNT.with(|c| c.get());
            assert!(
                after_verifies > before_verifies,
                "L7.2b: expected render-verify when overlapped multi-draw Image A is split"
            );

            // Draw #2 of Image A at (380, 630) MUST stay bright red (NOT blackened)!
            let out = mgr.get_raw_bytes(&info.doc_id).unwrap();
            let (w, h, bgra) = crate::with_pdfium(|api| {
                let d = crate::pdfium_ffi::OwnedDoc::from_bytes(api, out.clone(), None)?;
                crate::render::render_page_bgra(api, &d, 0, 1.0, 16384)
            })
            .unwrap();
            let px = ((380.0 / 595.0) * w as f32).round() as usize;
            let py = (((842.0 - 630.0) / 842.0) * h as f32).round() as usize;
            let off = (py * w as usize + px) * 4;
            let (r, g, b) = (bgra[off + 2], bgra[off + 1], bgra[off]);
            assert!(
                r > 180 && g < 80 && b < 80,
                "L7.2b: Image A draw #2 was blackened! rgb=({r},{g},{b})"
            );

            // Untouched Image B MUST still have only 1 stream copy in the output PDF!
            let out_doc = Document::load_mem(&out).unwrap();
            let im_b_copies = out_doc
                .objects
                .values()
                .filter(|o| {
                    o.as_stream().ok().is_some_and(|s| {
                        s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok()
                            == Some(b"Image".as_slice())
                            && s.decompressed_content()
                                .unwrap_or_else(|_| s.content.clone())
                                == im_b_bytes
                    })
                })
                .count();
            assert_eq!(
                im_b_copies, 1,
                "L7.2b: untouched multi-draw Image B must NOT be duplicated (found {im_b_copies} copies)!"
            );
        }
    }

    #[test]
    fn test_l7_3_pattern_check_only_for_pattern_painted_objects() {
        use lopdf::{dictionary, Document, Object, Stream};

        // Helper: build a 1-page PDF with an unreadable inheriting Form (`/FmBad`, forcing
        // `used_info == None`), a `/Pattern /PatSecret`, a secondary unreadable content stream
        // (`c2_bad`, forcing `pre_direct == None`), and custom primary content stream `c1_bytes`.
        let build_unreadable_pat_pdf = |c1_bytes: &[u8]| -> Vec<u8> {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let fm_bad = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "FormType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                    "Filter" => "BogusUnsupportedFilter",
                },
                b"BAD".to_vec(),
            )));
            let pat_secret = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "Pattern", "PatternType" => 1i64, "PaintType" => 1i64, "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 80.into(), 20.into()],
                    "XStep" => 80i64, "YStep" => 20i64,
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                },
                b"BT /F1 10 Tf 2 4 Td (L7_3_SECRET_PAT) Tj ET\n".to_vec(),
            )));
            let c1 = doc.add_object(Stream::new(lopdf::Dictionary::new(), c1_bytes.to_vec()));
            let c2_bad = doc.add_object(Stream::new(
                dictionary! { "Filter" => "BogusUnsupportedFilter" },
                b"GARBAGE".to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                    "XObject" => dictionary! { "FmBad" => fm_bad },
                    "Pattern" => dictionary! { "PatSecret" => pat_secret },
                },
                "Contents" => vec![c1.into(), c2_bad.into()],
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut out = Vec::new();
            doc.save_to(&mut out).unwrap();
            out
        };

        // --- (3a) Plain text (default black & explicit RGB) on page with /Pattern + unreadable stream -> MUST succeed! ---
        {
            let pdf = build_unreadable_pat_pdf(concat!(
                "q 1 0 0 1 520 40 cm /FmBad Do Q\n",
                "BT /F1 14 Tf 72 740 Td (PLAIN_DEFAULT_SECRET) Tj ET\n",
                "q 0 0 0 rg BT /F1 14 Tf 72 700 Td (PLAIN_RGB_SECRET) Tj ET Q\n",
                "q /Pattern cs /PatSecret scn 72 100 100 40 re f Q\n",
            ).as_bytes());
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_3a.pdf", pdf).unwrap();
            let r_text = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 765.0) / 842.0,
                w: 260.0 / 595.0,
                h: 85.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_text], [0, 0, 0, 255])
                .expect("L7.3a: redacting plain text on page with /Pattern + unreadable stream must NOT be falsely rejected");
            let txt = mgr.extract_page_text(&info.doc_id, 0).unwrap();
            assert!(!txt.contains("PLAIN_DEFAULT_SECRET"));
            assert!(!txt.contains("PLAIN_RGB_SECRET"));
        }

        // --- (3b) Plain text on page with /Pattern + compressed inline image `/F /Fl` (untouched stream) -> MUST succeed! ---
        {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let font_id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            });
            let pat_id = doc.add_object(Object::Stream(Stream::new(
                dictionary! {
                    "Type" => "Pattern", "PatternType" => 1i64, "PaintType" => 1i64, "TilingType" => 1i64,
                    "BBox" => vec![0.into(), 0.into(), 40.into(), 20.into()],
                    "XStep" => 40i64, "YStep" => 20i64,
                },
                b"0.2 0.5 0.8 rg 0 0 40 20 re f\n".to_vec(),
            )));
            let c_bi = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                b"q 20 0 0 20 400 100 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /Fl ID \x78\x9c\x63\x60\x00\x00\x00\x03\x00\x01 EI Q\n"
                    .to_vec(),
            ));
            let c_txt = doc.add_object(Stream::new(
                lopdf::Dictionary::new(),
                concat!(
                    "BT /F1 14 Tf 72 720 Td (BI_PAGE_TEXT_SECRET) Tj ET\n",
                    "q /Pattern cs /Pat1 scn 72 100 100 40 re f Q\n",
                )
                .as_bytes()
                .to_vec(),
            ));
            let p1 = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                    "Pattern" => dictionary! { "Pat1" => pat_id },
                },
                "Contents" => vec![c_bi.into(), c_txt.into()],
            });
            doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1,
            }));
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set(b"Root", root);
            let mut pdf = Vec::new();
            doc.save_to(&mut pdf).unwrap();

            let mgr = DocumentManager::new();
            let info = mgr.open_bytes("l7_3b_bi.pdf", pdf).unwrap();
            let r_text = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 745.0) / 842.0,
                w: 240.0 / 595.0,
                h: 40.0 / 842.0,
            };
            mgr.apply_redactions(&info.doc_id, 0, &[r_text], [0, 0, 0, 255])
                .expect("L7.3b: redacting plain text on page with /Pattern + compressed BI must succeed");
            assert!(!mgr.extract_page_text(&info.doc_id, 0).unwrap().contains("BI_PAGE_TEXT_SECRET"));
        }

        // --- (3c) Painted paths (Pattern-filled, Pattern-stroked, or solid-RGB when PDFium cannot
        //     distinguish Pattern from RGB) on page with /Pattern + unreadable stream -> MUST fail closed! ---
        for (label, c1_path) in [
            ("fill_pat", "q 1 0 0 1 520 40 cm /FmBad Do Q\nq /Pattern cs /PatSecret scn 72 650 120 60 re f Q\n"),
            ("stroke_pat", "q 1 0 0 1 520 40 cm /FmBad Do Q\nq /Pattern CS /PatSecret SCN 4 w 72 650 120 60 re S Q\n"),
            ("solid_path_conservative", "q 1 0 0 1 520 40 cm /FmBad Do Q\nq 1 0 0 rg 72 650 120 60 re f Q\n"),
        ] {
            let pdf = build_unreadable_pat_pdf(c1_path.as_bytes());
            let mgr = DocumentManager::new();
            let info = mgr.open_bytes(&format!("l7_3c_{label}.pdf"), pdf.clone()).unwrap();
            let r_pat = NormRect {
                x: 60.0 / 595.0,
                y: (842.0 - 720.0) / 842.0,
                w: 150.0 / 595.0,
                h: 80.0 / 842.0,
            };
            let res = mgr.apply_redactions(&info.doc_id, 0, &[r_pat], [0, 0, 0, 255]);
            assert!(
                res.is_err(),
                "L7.3c ({label}): redacting painted path with /Pattern + unreadable stream MUST fail closed!"
            );
            assert_eq!(mgr.get_raw_bytes(&info.doc_id).unwrap(), pdf);
        }
    }

#[test]
fn test_delete_pages_and_insert_blank_page_in_place_preserves_outlines_forms_meta_undo_enc_sig() {
    use crate::types::{SignCertSource, SignPdfReq};
    use lopdf::{dictionary, Document, Object, Stream};

    // Build a 4-page PDF with text on every page, /Outlines bookmarks, /Info metadata, and an AcroForm field
    let build_rich_pdf = || -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });

        let mut page_ids = Vec::new();
        for i in 0..4usize {
            let content = Stream::new(
                lopdf::Dictionary::new(),
                format!("BT /F1 16 Tf 72 720 Td (PAGE_MARKER_{i}) Tj ET\n").into_bytes(),
            );
            let content_id = doc.add_object(content);
            let pid = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                },
                "Contents" => content_id,
            });
            page_ids.push(pid);
        }

        // Attach a Widget form field on page 0
        let field_id = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "FT" => "Tx",
            "T" => Object::string_literal("ContractNo"),
            "V" => Object::string_literal("HD-2026-01"),
            "Rect" => vec![72.into(), 600.into(), 260.into(), 625.into()],
            "P" => page_ids[0],
        });
        doc.get_dictionary_mut(page_ids[0])
            .unwrap()
            .set(b"Annots", vec![field_id.into()]);
        let acroform_id = doc.add_object(dictionary! {
            "Fields" => vec![field_id.into()],
        });

        // Build Outlines pointing to page 0 ("Intro") and page 3 ("Appendix")
        let outlines_id = doc.new_object_id();
        let bm0_id = doc.new_object_id();
        let bm3_id = doc.new_object_id();
        doc.objects.insert(
            bm0_id,
            Object::Dictionary(dictionary! {
                "Title" => Object::string_literal("Intro"),
                "Parent" => outlines_id,
                "Next" => bm3_id,
                "Dest" => vec![page_ids[0].into(), Object::Name(b"Fit".to_vec())],
            }),
        );
        doc.objects.insert(
            bm3_id,
            Object::Dictionary(dictionary! {
                "Title" => Object::string_literal("Appendix"),
                "Parent" => outlines_id,
                "Prev" => bm0_id,
                "Dest" => vec![page_ids[3].into(), Object::Name(b"Fit".to_vec())],
            }),
        );
        doc.objects.insert(
            outlines_id,
            Object::Dictionary(dictionary! {
                "Type" => "Outlines",
                "First" => bm0_id,
                "Last" => bm3_id,
                "Count" => 2i64,
            }),
        );

        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => page_ids.iter().map(|&id| Object::Reference(id)).collect::<Vec<_>>(),
                "Count" => 4i64,
            }),
        );
        let root_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
            "Outlines" => outlines_id,
            "AcroForm" => acroform_id,
        });
        let info_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal("Contract Master"),
            "Author" => Object::string_literal("Legal Team"),
        });
        doc.trailer.set(b"Root", root_id);
        doc.trailer.set(b"Info", info_id);

        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    let pdf = build_rich_pdf();
    let mgr = DocumentManager::new();
    let info = mgr.open_bytes("rich.pdf", pdf).expect("open rich pdf");
    assert_eq!(info.page_count, 4);

    // 1. Error cases leave document completely unchanged
    let snap_before_err = mgr.get_raw_bytes(&info.doc_id).unwrap();
    assert!(mgr.delete_pages(&info.doc_id, &[]).is_err(), "empty delete must fail");
    assert!(
        mgr.delete_pages(&info.doc_id, &[1, 99]).is_err(),
        "out-of-range delete must fail without deleting page 1"
    );
    assert!(
        mgr.delete_pages(&info.doc_id, &[0, 1, 2, 3]).is_err(),
        "deleting all pages must fail"
    );
    assert!(
        mgr.insert_blank_page(&info.doc_id, 5, 0).is_err(),
        "insert at > total must fail"
    );
    assert!(
        mgr.insert_blank_page(&info.doc_id, 0, 4).is_err(),
        "insert like >= total must fail"
    );
    assert_eq!(mgr.get_raw_bytes(&info.doc_id).unwrap(), snap_before_err);
    assert_eq!(mgr.get_doc_info(&info.doc_id).unwrap().page_count, 4);

    // 2. Delete pages with duplicates and unsorted order: &[2, 1, 2] deletes pages 1 and 2
    let after_del = mgr
        .delete_pages(&info.doc_id, &[2, 1, 2])
        .expect("delete pages 1 and 2");
    assert_eq!(after_del.page_count, 2);
    assert!(after_del.can_undo);
    assert!(mgr.extract_page_text(&info.doc_id, 0).unwrap().contains("PAGE_MARKER_0"));
    assert!(mgr.extract_page_text(&info.doc_id, 1).unwrap().contains("PAGE_MARKER_3"));

    // Outlines, metadata, and AcroForm MUST survive in-place mutation
    let bms = mgr.get_bookmarks(&info.doc_id).unwrap();
    assert_eq!(bms.len(), 2, "Bookmarks must survive delete_pages: {bms:?}");
    assert_eq!(bms[0].title, "Intro");
    assert_eq!(bms[0].page_index, Some(0));
    assert_eq!(bms[1].title, "Appendix");
    assert_eq!(bms[1].page_index, Some(1));
    let meta = mgr.get_doc_metadata(&info.doc_id).unwrap();
    assert_eq!(meta.title, "Contract Master");
    assert_eq!(meta.author, "Legal Team");
    let raw_after_del = mgr.get_raw_bytes(&info.doc_id).unwrap();
    let parsed_del = Document::load_mem(&raw_after_del).unwrap();
    assert!(
        parsed_del.catalog().unwrap().has(b"AcroForm"),
        "AcroForm must survive delete_pages"
    );

    // 3. Undo & Redo for delete_pages
    let after_undo = mgr.undo(&info.doc_id).expect("undo delete");
    assert_eq!(after_undo.page_count, 4);
    assert!(mgr.extract_page_text(&info.doc_id, 1).unwrap().contains("PAGE_MARKER_1"));
    assert!(mgr.extract_page_text(&info.doc_id, 2).unwrap().contains("PAGE_MARKER_2"));
    let after_redo = mgr.redo(&info.doc_id).expect("redo delete");
    assert_eq!(after_redo.page_count, 2);
    assert!(mgr.extract_page_text(&info.doc_id, 1).unwrap().contains("PAGE_MARKER_3"));

    // 4. Insert blank page matching a cropped + 90°-rotated page's visual display size
    // Page 0 starts 595x842; crop to 60% width x 75% height, then rotate +90°
    let cropped = mgr
        .crop_pages(
            &info.doc_id,
            &[0],
            NormRect {
                x: 0.1,
                y: 0.1,
                w: 0.6,
                h: 0.75,
            },
        )
        .expect("crop page 0");
    let rotated = mgr.rotate_pages(&info.doc_id, &[0], 1).expect("rotate page 0");
    let like_w = rotated.pages[0].width_pt;
    let like_h = rotated.pages[0].height_pt;
    assert!((like_w - 842.0 * 0.75).abs() < 2.0, "expected rotated width ~631.5, got {like_w} (cropped={:?})", cropped.pages[0]);
    assert!((like_h - 595.0 * 0.6).abs() < 2.0, "expected rotated height ~357.0, got {like_h}");
    assert_eq!(rotated.pages[0].rotation, 1);

    // Insert blank page at index 1 (after page 0) like page 0
    let after_ins = mgr
        .insert_blank_page(&info.doc_id, 1, 0)
        .expect("insert blank page at 1 like 0");
    assert_eq!(after_ins.page_count, 3);
    assert!((after_ins.pages[1].width_pt - like_w).abs() < 1.0);
    assert!((after_ins.pages[1].height_pt - like_h).abs() < 1.0);
    assert_eq!(after_ins.pages[1].rotation, 0, "new blank page should not need /Rotate");
    assert!(mgr.extract_page_text(&info.doc_id, 1).unwrap().trim().is_empty());
    assert!(mgr.extract_page_text(&info.doc_id, 2).unwrap().contains("PAGE_MARKER_3"));

    // Outlines MUST still survive and shift Appendix from 1 -> 2
    let bms2 = mgr.get_bookmarks(&info.doc_id).unwrap();
    assert_eq!(bms2.len(), 2, "Bookmarks must survive insert_blank_page: {bms2:?}");
    assert_eq!(bms2[0].page_index, Some(0));
    assert_eq!(bms2[1].page_index, Some(2));

    // Also test insert at 0 and insert at end (page_count)
    let after_ins0 = mgr.insert_blank_page(&info.doc_id, 0, 2).expect("insert at 0");
    assert_eq!(after_ins0.page_count, 4);
    let after_ins_end = mgr.insert_blank_page(&info.doc_id, 4, 0).expect("insert at end");
    assert_eq!(after_ins_end.page_count, 5);

    // Undo / Redo insert_blank_page
    let u1 = mgr.undo(&info.doc_id).expect("undo insert end");
    assert_eq!(u1.page_count, 4);
    let r1 = mgr.redo(&info.doc_id).expect("redo insert end");
    assert_eq!(r1.page_count, 5);

    // 5. Password-protected PDF preserves encryption across insert_blank_page & delete_pages
    let enc_doc = mgr.open_bytes("enc_src.pdf", build_rich_pdf()).unwrap();
    mgr.set_doc_password(&enc_doc.doc_id, Some("pw-nut-trang".into()))
        .expect("encrypt pdf");
    let enc_ins = mgr
        .insert_blank_page(&enc_doc.doc_id, 1, 0)
        .expect("insert on encrypted");
    assert_eq!(enc_ins.page_count, 5);
    let enc_del = mgr
        .delete_pages(&enc_doc.doc_id, &[2])
        .expect("delete on encrypted");
    assert_eq!(enc_del.page_count, 4);
    let enc_bytes = mgr.get_raw_bytes(&enc_doc.doc_id).unwrap();
    assert!(
        crate::security::is_pdf_encrypted(&enc_bytes),
        "encrypted PDF must stay encrypted"
    );
    let mgr_reopen = DocumentManager::new();
    assert!(
        mgr_reopen
            .open_detached_bytes(enc_bytes.clone(), "enc.pdf".into(), None, false, None)
            .is_err(),
        "encrypted PDF must still reject empty password"
    );
    let reopened_enc = mgr_reopen
        .open_detached_bytes(
            enc_bytes,
            "enc.pdf".into(),
            None,
            false,
            Some("pw-nut-trang".into()),
        )
        .expect("reopen encrypted with password");
    assert_eq!(reopened_enc.page_count, 4);

    // 6. Digitally signed PDF handles insert_blank_page & delete_pages like rotate_pages (incremental save)
    let sig_doc = mgr.open_bytes("signed_src.pdf", build_rich_pdf()).unwrap();
    mgr.sign_pdf(
        &sig_doc.doc_id,
        &SignPdfReq {
            source: SignCertSource::SelfSigned {
                common_name: "NutTrang Signer".into(),
            },
            page_index: 0,
            rect: NormRect {
                x: 0.6,
                y: 0.8,
                w: 0.3,
                h: 0.1,
            },
            signer_label: "NutTrang Signer".into(),
            reason: "Approve".into(),
            location: "VN".into(),
            stamp_png_bytes: None,
        },
    )
    .expect("sign pdf");
    let sig_ins = mgr
        .insert_blank_page(&sig_doc.doc_id, 4, 0)
        .expect("insert on signed pdf");
    assert_eq!(sig_ins.page_count, 5);
    let sig_del = mgr
        .delete_pages(&sig_doc.doc_id, &[3])
        .expect("delete on signed pdf");
    assert_eq!(sig_del.page_count, 4);
    let sigs = mgr.verify_pdf_signatures(&sig_doc.doc_id).expect("verify sigs");
    assert_eq!(sigs.len(), 1);
    assert!(
        sigs[0].signed_revision_end.is_some(),
        "incremental save on signed PDF must preserve recoverable signed revision"
    );
}

fn build_text_pages_pdf(labels: &[&str], initial_rotations: &[i32]) -> Vec<u8> {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let mut page_ids = Vec::with_capacity(labels.len());
    for (i, label) in labels.iter().enumerate() {
        let content = Stream::new(
            lopdf::Dictionary::new(),
            format!("BT /F1 18 Tf 72 720 Td ({label}) Tj ET\n").into_bytes(),
        );
        let content_id = doc.add_object(content);
        let mut pdict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
            },
            "Contents" => content_id,
        };
        let rot = initial_rotations.get(i).copied().unwrap_or(0).rem_euclid(4);
        if rot != 0 {
            pdict.set(b"Rotate", Object::Integer((rot * 90) as i64));
        }
        page_ids.push(doc.add_object(pdict));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => page_ids.iter().map(|&id| Object::Reference(id)).collect::<Vec<_>>(),
            "Count" => page_ids.len() as i64,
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

#[test]
fn test_combine_interleaved_repeated_and_rotations() {
    use crate::types::CombinePage;

    let mgr = DocumentManager::new();
    let a = mgr
        .open_bytes(
            "source_a.pdf",
            build_text_pages_pdf(&["A_PAGE_1", "A_PAGE_2", "A_PAGE_3"], &[0, 1, 0]),
        )
        .expect("open A");
    let b = mgr
        .open_bytes(
            "source_b.pdf",
            build_text_pages_pdf(&["B_PAGE_1", "B_PAGE_2"], &[0, 2]),
        )
        .expect("open B");

    let picks = vec![
        CombinePage { doc_id: a.doc_id.clone(), page_index: 1, rotate_delta: 1 },  // rot 1+1=2
        CombinePage { doc_id: b.doc_id.clone(), page_index: 0, rotate_delta: 3 },  // rot 0+3=3
        CombinePage { doc_id: a.doc_id.clone(), page_index: 0, rotate_delta: -1 }, // rot 0-1=3
        CombinePage { doc_id: b.doc_id.clone(), page_index: 1, rotate_delta: 0 },  // rot 2+0=2
        CombinePage { doc_id: a.doc_id.clone(), page_index: 1, rotate_delta: 0 },  // repeated A p1, rot 1
        CombinePage { doc_id: a.doc_id.clone(), page_index: 2, rotate_delta: 2 },  // rot 0+2=2
    ];

    let combined = mgr
        .combine_pages_to_doc(&picks, "Combined 2026-12-25.pdf")
        .expect("combine pages");

    assert_eq!(combined.file_name, "Combined 2026-12-25.pdf");
    assert!(combined.file_path.is_none());
    assert!(combined.dirty);
    assert!(!combined.is_encrypted);
    assert_eq!(combined.page_count, 6);

    let expected_texts = [
        "A_PAGE_2", "B_PAGE_1", "A_PAGE_1", "B_PAGE_2", "A_PAGE_2", "A_PAGE_3",
    ];
    let expected_rots = [2, 3, 3, 2, 1, 2];
    for i in 0..6 {
        let txt = mgr.extract_page_text(&combined.doc_id, i).expect("extract text");
        assert!(
            txt.contains(expected_texts[i]),
            "page {i}: expected {}, got {txt:?}",
            expected_texts[i]
        );
        assert_eq!(
            combined.pages[i].rotation.rem_euclid(4),
            expected_rots[i],
            "page {i} rotation mismatch"
        );
    }

    // Source tabs must remain completely unchanged
    let a_after = mgr.get_doc_info(&a.doc_id).unwrap();
    let b_after = mgr.get_doc_info(&b.doc_id).unwrap();
    assert_eq!(a_after.page_count, 3);
    assert_eq!(a_after.pages[1].rotation, 1);
    assert_eq!(a_after.revision, a.revision);
    assert_eq!(b_after.page_count, 2);
    assert_eq!(b_after.pages[1].rotation, 2);
    assert_eq!(b_after.revision, b.revision);
}

#[test]
fn test_combine_carries_unsaved_edits() {
    use crate::types::CombinePage;

    let mgr = DocumentManager::new();
    let a = mgr
        .open_bytes("draft_a.pdf", build_text_pages_pdf(&["ORIG_A"], &[0]))
        .expect("open a");
    let b = mgr
        .open_bytes("draft_b.pdf", build_text_pages_pdf(&["ORIG_B"], &[0]))
        .expect("open b");

    let a_edited = mgr
        .add_text_object(
            &a.doc_id,
            0,
            "UNSAVED_EDIT_ALPHA",
            0.15,
            0.35,
            "Arial",
            false,
            false,
            16.0,
            [0, 0, 0, 255],
        )
        .expect("edit a");
    let b_edited = mgr
        .add_text_object(
            &b.doc_id,
            0,
            "UNSAVED_EDIT_BETA",
            0.15,
            0.35,
            "Arial",
            false,
            false,
            16.0,
            [0, 0, 0, 255],
        )
        .expect("edit b");
    assert!(a_edited.dirty && b_edited.dirty);

    let combined = mgr
        .combine_pages_to_doc(
            &[
                CombinePage { doc_id: b.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: a.doc_id.clone(), page_index: 0, rotate_delta: 0 },
            ],
            "UnsavedMerged.pdf",
        )
        .expect("combine unsaved");

    assert_eq!(combined.page_count, 2);
    assert!(mgr.extract_page_text(&combined.doc_id, 0).unwrap().contains("UNSAVED_EDIT_BETA"));
    assert!(mgr.extract_page_text(&combined.doc_id, 1).unwrap().contains("UNSAVED_EDIT_ALPHA"));
}

#[test]
fn test_combine_password_protection_first_protected_source() {
    use crate::types::CombinePage;

    let mgr = DocumentManager::new();
    let plain_bytes = build_text_pages_pdf(&["PLAIN_P1"], &[0]);
    let enc1_bytes = crate::security::encrypt_pdf_bytes(
        &build_text_pages_pdf(&["ENC1_P1"], &[0]),
        "pw-alpha",
        "pw-alpha",
    )
    .expect("encrypt 1");
    let enc2_bytes = crate::security::encrypt_pdf_bytes(
        &build_text_pages_pdf(&["ENC2_P1"], &[0]),
        "pw-beta",
        "pw-beta",
    )
    .expect("encrypt 2");

    let plain = mgr.open_bytes("plain.pdf", plain_bytes).expect("open plain");
    let enc1 = mgr
        .open_detached_bytes(
            enc1_bytes,
            "enc1.pdf".into(),
            None,
            false,
            Some("pw-alpha".into()),
        )
        .expect("open enc1");
    let enc2 = mgr
        .open_detached_bytes(
            enc2_bytes,
            "enc2.pdf".into(),
            None,
            false,
            Some("pw-beta".into()),
        )
        .expect("open enc2");
    assert!(!plain.is_encrypted);
    assert!(enc1.is_encrypted);
    assert!(enc2.is_encrypted);

    // Order: plain -> enc2 -> enc1 => protection must come from enc2 ("pw-beta")
    let out_enc = mgr
        .combine_pages_to_doc(
            &[
                CombinePage { doc_id: plain.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: enc2.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: enc1.doc_id.clone(), page_index: 0, rotate_delta: 0 },
            ],
            "ProtectedCombined.pdf",
        )
        .expect("combine protected");
    assert!(out_enc.is_encrypted);
    assert_eq!(out_enc.page_count, 3);

    let raw = mgr.get_raw_bytes(&out_enc.doc_id).unwrap();
    assert!(crate::security::is_pdf_encrypted(&raw));
    let verifier = DocumentManager::new();
    assert!(
        verifier
            .open_detached_bytes(raw.clone(), "check.pdf".into(), None, false, None)
            .is_err(),
        "protected combined PDF must reject empty password"
    );
    assert!(
        verifier
            .open_detached_bytes(
                raw.clone(),
                "check.pdf".into(),
                None,
                false,
                Some("pw-alpha".into()),
            )
            .is_err(),
        "protected combined PDF must use FIRST protected source password (pw-beta), not pw-alpha"
    );
    let reopened = verifier
        .open_detached_bytes(
            raw,
            "check.pdf".into(),
            None,
            false,
            Some("pw-beta".into()),
        )
        .expect("reopen with pw-beta");
    assert_eq!(reopened.page_count, 3);
    assert!(verifier.extract_page_text(&reopened.doc_id, 0).unwrap().contains("PLAIN_P1"));
    assert!(verifier.extract_page_text(&reopened.doc_id, 1).unwrap().contains("ENC2_P1"));
    assert!(verifier.extract_page_text(&reopened.doc_id, 2).unwrap().contains("ENC1_P1"));

    // Unprotected sources only => unprotected output
    let out_plain = mgr
        .combine_pages_to_doc(
            &[
                CombinePage { doc_id: plain.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: plain.doc_id.clone(), page_index: 0, rotate_delta: 0 },
            ],
            "PlainCombined.pdf",
        )
        .expect("combine plain");
    assert!(!out_plain.is_encrypted);
    let raw_plain = mgr.get_raw_bytes(&out_plain.doc_id).unwrap();
    assert!(!crate::security::is_pdf_encrypted(&raw_plain));
}

#[test]
fn test_combine_preserves_annotations_form_fields_and_signature_visuals_pixels() {
    use crate::types::{CombinePage, CreateAnnotationReq, SignCertSource, SignPdfReq};
    use lopdf::{dictionary, Document, Object, Stream};

    // Helper: build a PDF with filled form field (no /AP, relies on /AcroForm /DR + /NeedAppearances),
    // a hierarchical parent/child form field, and an external-style /Sig widget with visual /AP /N.
    let build_form_and_ext_sig_pdf = |field_val: &str, with_ext_sig: bool| -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let content_id = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            format!("BT /F1 16 Tf 72 760 Td (FORM_BASE_{field_val}) Tj ET\n").into_bytes(),
        ));
        let page_id = doc.new_object_id();

        // Filled text widget WITHOUT /AP stream (needs /AcroForm to render in PDFium!)
        let tx_widget_id = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "FT" => "Tx",
            "T" => Object::string_literal("ContractNo"),
            "V" => Object::string_literal(field_val),
            "DA" => Object::string_literal("/Helv 14 Tf 0 0 0.8 rg"),
            "Rect" => vec![72.into(), 650.into(), 320.into(), 680.into()],
            "F" => 4i64,
            "P" => page_id,
        });

        // Hierarchical parent field + child widget
        let parent_id = doc.new_object_id();
        let child_widget_id = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "Parent" => parent_id,
            "Rect" => vec![72.into(), 590.into(), 320.into(), 620.into()],
            "F" => 4i64,
            "P" => page_id,
        });
        doc.objects.insert(
            parent_id,
            Object::Dictionary(dictionary! {
                "FT" => "Tx",
                "T" => Object::string_literal("Department"),
                "V" => Object::string_literal("ENG-2026"),
                "DA" => Object::string_literal("/Helv 12 Tf 0.1 0.5 0.1 rg"),
                "Kids" => vec![child_widget_id.into()],
            }),
        );

        let mut annots: Vec<Object> = vec![tx_widget_id.into(), child_widget_id.into()];
        let mut fields: Vec<Object> = vec![tx_widget_id.into(), parent_id.into()];

        if with_ext_sig {
            // External-style digital signature widget whose visible badge is ONLY inside /AP /N
            let ap_stream = Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Form",
                    "BBox" => vec![0.into(), 0.into(), 180.into(), 60.into()],
                    "Resources" => dictionary! {
                        "Font" => dictionary! { "F1" => font_id },
                    },
                },
                b"q 0.85 0.1 0.1 rg 0 0 180 60 re f 1 1 1 rg BT /F1 14 Tf 14 24 Td (DIGITALLY SIGNED) Tj ET Q\n"
                    .to_vec(),
            );
            let ap_id = doc.add_object(ap_stream);
            let sig_val_id = doc.add_object(dictionary! {
                "Type" => "Sig",
                "Filter" => "Adobe.PPKLite",
                "SubFilter" => "adbe.pkcs7.detached",
                "ByteRange" => vec![0.into(), 10.into(), 20.into(), 30.into()],
                "Contents" => Object::String(vec![0u8; 32], lopdf::StringFormat::Hexadecimal),
            });
            let sig_widget_id = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Sig",
                "T" => Object::string_literal("ExtSig1"),
                "V" => sig_val_id,
                "Rect" => vec![350.into(), 500.into(), 530.into(), 560.into()],
                "F" => 132i64,
                "P" => page_id,
                "AP" => dictionary! { "N" => ap_id },
            });
            annots.push(sig_widget_id.into());
            fields.push(sig_widget_id.into());
        }

        doc.objects.insert(
            page_id,
            Object::Dictionary(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font_id },
                },
                "Contents" => content_id,
                "Annots" => annots,
            }),
        );
        let acroform_id = doc.add_object(dictionary! {
            "Fields" => fields,
            "NeedAppearances" => true,
            "DR" => dictionary! {
                "Font" => dictionary! { "Helv" => font_id },
            },
            "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        });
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
            "AcroForm" => acroform_id,
        });
        doc.trailer.set(b"Root", root_id);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    };

    let mgr = DocumentManager::new();
    let doc1 = mgr
        .open_bytes("form_annot.pdf", build_form_and_ext_sig_pdf("HD-ALPHA-01", false))
        .expect("open doc1");
    // Add Highlight + Note + Ink annotations to doc1 page 0
    mgr.add_page_annotation(
        &doc1.doc_id,
        0,
        &CreateAnnotationReq::Highlight {
            rects: vec![NormRect { x: 0.12, y: 0.08, w: 0.35, h: 0.04 }],
            color_rgba: [255, 230, 0, 160],
        },
    )
    .expect("add highlight");
    mgr.add_page_annotation(
        &doc1.doc_id,
        0,
        &CreateAnnotationReq::Note {
            x: 0.8,
            y: 0.15,
            contents: "Check this clause".into(),
            color_rgba: [255, 190, 20, 255],
        },
    )
    .expect("add note");
    mgr.add_page_annotation(
        &doc1.doc_id,
        0,
        &CreateAnnotationReq::Ink {
            strokes: vec![vec![[0.15, 0.45], [0.35, 0.48], [0.45, 0.43]]],
            color_rgba: [200, 20, 20, 255],
            stroke_width: 3.0,
        },
    )
    .expect("add ink");

    // Source 2: colliding field name "ContractNo" = "HD-BETA-02" + external /Sig /AP widget
    let doc2 = mgr
        .open_bytes("ext_sig_form.pdf", build_form_and_ext_sig_pdf("HD-BETA-02", true))
        .expect("open doc2");

    // Source 3: signed with RustPDF's own sign_pdf
    let doc3 = mgr
        .open_bytes("rustpdf_signed.pdf", build_text_pages_pdf(&["SIGNED_CONTRACT"], &[0]))
        .expect("open doc3");
    mgr.sign_pdf(
        &doc3.doc_id,
        &SignPdfReq {
            source: SignCertSource::SelfSigned {
                common_name: "Combine Signer".into(),
            },
            page_index: 0,
            rect: NormRect { x: 0.55, y: 0.78, w: 0.35, h: 0.12 },
            signer_label: "Combine Signer".into(),
            reason: "Approved".into(),
            location: "VN".into(),
            stamp_png_bytes: None,
        },
    )
    .expect("sign doc3");

    let render_doc_page = |doc_id: &str, p_idx: usize| -> (u32, u32, Vec<u8>) {
        let bytes = mgr.get_raw_bytes(doc_id).unwrap();
        with_pdfium(|api| {
            let d = OwnedDoc::from_bytes(api, bytes, None)?;
            render_page_bgra(api, &d, p_idx, 1.0, 1200)
        })
        .unwrap()
    };

    let orig1 = render_doc_page(&doc1.doc_id, 0);
    let orig2 = render_doc_page(&doc2.doc_id, 0);
    let orig3 = render_doc_page(&doc3.doc_id, 0);

    // Combine: [doc1 p0, doc2 p0, doc3 p0, doc1 p0 (repeated!)]
    let combined = mgr
        .combine_pages_to_doc(
            &[
                CombinePage { doc_id: doc1.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: doc2.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: doc3.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: doc1.doc_id.clone(), page_index: 0, rotate_delta: 0 },
            ],
            "RichCombined.pdf",
        )
        .expect("combine rich");
    assert_eq!(combined.page_count, 4);

    let assert_pixels_match = |label: &str, a: &(u32, u32, Vec<u8>), b: &(u32, u32, Vec<u8>)| {
        assert_eq!((a.0, a.1), (b.0, b.1), "{label}: dimensions mismatch");
        let total_px = (a.0 as usize) * (a.1 as usize);
        let mut diff_px = 0usize;
        for (pa, pb) in a.2.as_chunks::<4>().0.iter().zip(b.2.as_chunks::<4>().0.iter()) {
            let d = (pa[0] as i32 - pb[0] as i32)
                .abs()
                .max((pa[1] as i32 - pb[1] as i32).abs())
                .max((pa[2] as i32 - pb[2] as i32).abs());
            if d > 8 {
                diff_px += 1;
            }
        }
        let ratio = (diff_px as f64) / (total_px.max(1) as f64);
        assert!(
            ratio < 0.002,
            "{label}: pixel diff too large: {diff_px}/{total_px} ({:.4}%)",
            ratio * 100.0
        );
    };

    let assert_non_white_in_pdf_rect = |label: &str, img: &(u32, u32, Vec<u8>), rect_pdf: [f32; 4]| {
        let (w, h, ref bgra) = *img;
        // PDF media box is 595 x 842; image is rendered at scale 1.0 (top-down Y)
        let x0 = ((rect_pdf[0] / 595.0) * w as f32).floor().max(0.0) as u32;
        let x1 = ((rect_pdf[2] / 595.0) * w as f32).ceil().min(w as f32) as u32;
        let y0 = (((842.0 - rect_pdf[3]) / 842.0) * h as f32).floor().max(0.0) as u32;
        let y1 = (((842.0 - rect_pdf[1]) / 842.0) * h as f32).ceil().min(h as f32) as u32;
        let mut non_white = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let off = ((y * w + x) * 4) as usize;
                if bgra[off] < 245 || bgra[off + 1] < 245 || bgra[off + 2] < 245 {
                    non_white += 1;
                }
            }
        }
        assert!(
            non_white >= 20,
            "{label}: expected visible pixels in rect {:?}, found only {non_white}",
            rect_pdf
        );
    };

    // Sanity-check that original pages genuinely rendered visible form fields and signature visuals
    assert_non_white_in_pdf_rect("orig1 tx field", &orig1, [72.0, 650.0, 320.0, 680.0]);
    assert_non_white_in_pdf_rect("orig1 hierarchical field", &orig1, [72.0, 590.0, 320.0, 620.0]);
    assert_non_white_in_pdf_rect("orig2 ext sig AP", &orig2, [350.0, 500.0, 530.0, 560.0]);
    assert_non_white_in_pdf_rect("orig3 rustpdf sig", &orig3, [320.0, 70.0, 540.0, 190.0]);

    let comb0 = render_doc_page(&combined.doc_id, 0);
    let comb1 = render_doc_page(&combined.doc_id, 1);
    let comb2 = render_doc_page(&combined.doc_id, 2);
    let comb3 = render_doc_page(&combined.doc_id, 3);

    assert_pixels_match("page 0 (doc1 form+annots)", &orig1, &comb0);
    assert_pixels_match("page 1 (doc2 ext sig+colliding form)", &orig2, &comb1);
    assert_pixels_match("page 2 (doc3 rustpdf signed)", &orig3, &comb2);
    assert_pixels_match("page 3 (doc1 repeated)", &orig1, &comb3);

    // Ensure form fields & signature visuals are visibly rendered in the combined pages too
    assert_non_white_in_pdf_rect("comb0 tx field", &comb0, [72.0, 650.0, 320.0, 680.0]);
    assert_non_white_in_pdf_rect("comb1 ext sig AP", &comb1, [350.0, 500.0, 530.0, 560.0]);
    assert_non_white_in_pdf_rect("comb2 rustpdf sig", &comb2, [320.0, 70.0, 540.0, 190.0]);

    // Verify no spurious invalid-signature entries were carried over
    let comb_sigs = mgr.verify_pdf_signatures(&combined.doc_id).unwrap();
    assert!(
        comb_sigs.is_empty(),
        "combined doc should not carry broken signature dicts, got {comb_sigs:?}"
    );

    // Verify the highlight/note/ink annotations also still exist in metadata on page 0
    let annots_p0 = mgr.list_page_annotations(&combined.doc_id, 0).unwrap();
    assert!(
        annots_p0.len() >= 3,
        "expected highlight+note+ink annotations to survive, got {}",
        annots_p0.len()
    );

    // Merging the same files keeps fields, stamps and annotations just as well
    let merged = mgr
        .merge_files_to_doc(
            &[&doc1, &doc2, &doc3].map(|d| crate::types::MergeInput::Doc { doc_id: d.doc_id.clone() }),
            None,
            "RichMerged.pdf",
        )
        .expect("merge rich");
    for (i, orig) in [&orig1, &orig2, &orig3].into_iter().enumerate() {
        assert_pixels_match(&format!("merged page {i}"), orig, &render_doc_page(&merged.doc_id, i));
    }
    assert!(mgr.verify_pdf_signatures(&merged.doc_id).unwrap().is_empty());
    assert!(mgr.list_page_annotations(&merged.doc_id, 0).unwrap().len() >= 3);
}

#[test]
fn test_combine_errors_report_file_name_and_create_no_doc() {
    use crate::types::CombinePage;

    let mgr = DocumentManager::new();
    let a = mgr
        .open_bytes("alpha_report.pdf", build_text_pages_pdf(&["P1", "P2"], &[0, 0]))
        .expect("open a");
    let before_ids = mgr.open_doc_ids().0;

    // 1. Empty list
    assert!(mgr.combine_pages_to_doc(&[], "Empty.pdf").is_err());
    assert_eq!(mgr.open_doc_ids().0, before_ids);

    // 2. Non-existent / closed doc_id
    assert!(
        mgr.combine_pages_to_doc(
            &[CombinePage { doc_id: "missing-doc-id".into(), page_index: 0, rotate_delta: 0 }],
            "Missing.pdf",
        )
        .is_err()
    );
    assert_eq!(mgr.open_doc_ids().0, before_ids);

    // 3. Out-of-range page index must include source file name
    let err = mgr
        .combine_pages_to_doc(
            &[
                CombinePage { doc_id: a.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: a.doc_id.clone(), page_index: 5, rotate_delta: 0 },
            ],
            "OutOfRange.pdf",
        )
        .expect_err("out of range must fail");
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("alpha_report.pdf"),
        "out-of-range error must mention file name, got: {err_msg}"
    );
    assert_eq!(mgr.open_doc_ids().0, before_ids);
}

#[test]
fn test_combine_no_file_bloat_30_pages_each_interleaved() {
    use crate::types::CombinePage;
    use lopdf::{dictionary, Document, Object, Stream};

    // Build a 30-page PDF where all 30 pages share ONE large embedded font stream (~160 KB)
    // and ONE large high-entropy JPEG image XObject (~160 KB).
    let build_heavy_shared_pdf = |tag: &str, seed: u32| -> Vec<u8> {
        // Generate a noisy 384x384 RGB image encoded as high-quality JPEG (~120-200 KB)
        let w: u32 = 384;
        let h: u32 = 384;
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        let mut state: u32 = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        for px in rgb.as_chunks_mut::<3>().0 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            px[0] = (state >> 24) as u8;
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            px[1] = (state >> 24) as u8;
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            px[2] = (state >> 24) as u8;
        }
        let mut jpeg_bytes = Vec::new();
        {
            use image::codecs::jpeg::JpegEncoder;
            let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, 95);
            enc.encode(&rgb, w, h, image::ColorType::Rgb8.into()).unwrap();
        }
        assert!(jpeg_bytes.len() > 80_000, "expected large JPEG, got {}", jpeg_bytes.len());

        // Real embedded TrueType font bytes from Windows Fonts (or large synthetic TTF payload)
        let font_bytes: Vec<u8> = std::fs::read(r"C:\Windows\Fonts\arial.ttf")
            .or_else(|_| std::fs::read(r"C:\Windows\Fonts\segoeui.ttf"))
            .or_else(|_| std::fs::read(r"C:\Windows\Fonts\consola.ttf"))
            .unwrap_or_else(|_| {
                let mut v = vec![0u8; 180_000];
                let mut s = seed ^ 0x9E37_79B9;
                for b in &mut v {
                    s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *b = (s >> 24) as u8;
                }
                v
            });

        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let font_stream_id = doc.add_object(Stream::new(
            dictionary! { "Length1" => font_bytes.len() as i64 },
            font_bytes,
        ));
        let font_desc_id = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => format!("EmbFont{tag}"),
            "Flags" => 32i64,
            "FontBBox" => vec![(-200).into(), (-200).into(), 1000.into(), 900.into()],
            "ItalicAngle" => 0i64,
            "Ascent" => 800i64,
            "Descent" => -200i64,
            "CapHeight" => 700i64,
            "StemV" => 80i64,
            "FontFile2" => font_stream_id,
        });
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "TrueType",
            "BaseFont" => format!("EmbFont{tag}"),
            "FirstChar" => 32i64,
            "LastChar" => 126i64,
            "Widths" => (32..=126).map(|_| Object::Integer(550)).collect::<Vec<_>>(),
            "Encoding" => "WinAnsiEncoding",
            "FontDescriptor" => font_desc_id,
        });
        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => w as i64,
                "Height" => h as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8i64,
                "Filter" => "DCTDecode",
            },
            jpeg_bytes,
        ));
        let shared_res_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Im1" => img_id },
        });

        let mut page_ids = Vec::with_capacity(30);
        for i in 0..30usize {
            let content = Stream::new(
                lopdf::Dictionary::new(),
                format!(
                    "q 240 0 0 240 72 420 cm /Im1 Do Q\nBT /F1 16 Tf 72 720 Td ({tag}_PAGE_{i:02}) Tj ET\n"
                )
                .into_bytes(),
            );
            let content_id = doc.add_object(content);
            page_ids.push(doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => shared_res_id,
                "Contents" => content_id,
            }));
        }

        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => page_ids.iter().map(|&id| Object::Reference(id)).collect::<Vec<_>>(),
                "Count" => 30i64,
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
    };

    let bytes_a = build_heavy_shared_pdf("SRC_A", 11);
    let bytes_b = build_heavy_shared_pdf("SRC_B", 97);
    let sum_sources = bytes_a.len() + bytes_b.len();

    let mgr = DocumentManager::new();
    let doc_a = mgr.open_bytes("heavy_a.pdf", bytes_a).expect("open heavy A");
    let doc_b = mgr.open_bytes("heavy_b.pdf", bytes_b).expect("open heavy B");

    let mut picks = Vec::with_capacity(60);
    for i in 0..30usize {
        picks.push(CombinePage { doc_id: doc_a.doc_id.clone(), page_index: i, rotate_delta: 0 });
        picks.push(CombinePage { doc_id: doc_b.doc_id.clone(), page_index: i, rotate_delta: 0 });
    }

    let combined = mgr
        .combine_pages_to_doc(&picks, "Interleaved60.pdf")
        .expect("combine 60 interleaved pages");
    assert_eq!(combined.page_count, 60);

    // Spot-check interleaved text ordering
    assert!(mgr.extract_page_text(&combined.doc_id, 0).unwrap().contains("SRC_A_PAGE_00"));
    assert!(mgr.extract_page_text(&combined.doc_id, 1).unwrap().contains("SRC_B_PAGE_00"));
    assert!(mgr.extract_page_text(&combined.doc_id, 28).unwrap().contains("SRC_A_PAGE_14"));
    assert!(mgr.extract_page_text(&combined.doc_id, 29).unwrap().contains("SRC_B_PAGE_14"));
    assert!(mgr.extract_page_text(&combined.doc_id, 58).unwrap().contains("SRC_A_PAGE_29"));
    assert!(mgr.extract_page_text(&combined.doc_id, 59).unwrap().contains("SRC_B_PAGE_29"));

    let out_bytes = mgr.get_raw_bytes(&combined.doc_id).unwrap();
    let max_allowed = ((sum_sources as f64) * 1.2) as usize;
    assert!(
        out_bytes.len() <= max_allowed,
        "combined PDF bloated: {} bytes > 1.2x ({} bytes) of source sum {} bytes (ratio {:.2}x)",
        out_bytes.len(),
        max_allowed,
        sum_sources,
        (out_bytes.len() as f64) / (sum_sources as f64)
    );
}

#[test]
fn test_combine_repeated_page_annotations_are_independent() {
    use crate::types::{CombinePage, CreateAnnotationReq};
    use lopdf::{dictionary, Document, Object, ObjectId, Stream};
    use std::collections::HashSet;

    // Build a widget-free PDF page with Highlight + linked /Popup (/Parent),
    // Note + reply (/IRT), and Stamp referencing a shared /AP /N form stream.
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content_id = doc.add_object(Stream::new(
        lopdf::Dictionary::new(),
        b"BT /F1 16 Tf 72 760 Td (REPEAT_ANNOT_BASE) Tj ET\n".to_vec(),
    ));

    let hl_id = doc.new_object_id();
    let popup_id = doc.new_object_id();
    doc.objects.insert(
        hl_id,
        Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Highlight",
            "Rect" => vec![72.into(), 700.into(), 280.into(), 722.into()],
            "QuadPoints" => vec![
                72.into(), 722.into(), 280.into(), 722.into(),
                72.into(), 700.into(), 280.into(), 700.into(),
            ],
            "C" => vec![1.0f32.into(), 0.92f32.into(), 0.0f32.into()],
            "Contents" => Object::string_literal("Highlight linked to popup"),
            "F" => 4i64,
            "P" => page_id,
            "Popup" => popup_id,
        }),
    );
    doc.objects.insert(
        popup_id,
        Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Popup",
            "Rect" => vec![300.into(), 650.into(), 480.into(), 730.into()],
            "Parent" => hl_id,
            "Open" => false,
            "P" => page_id,
        }),
    );

    let note_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![420.into(), 700.into(), 444.into(), 724.into()],
        "C" => vec![1.0f32.into(), 0.7f32.into(), 0.1f32.into()],
        "Contents" => Object::string_literal("Original note text"),
        "Name" => "Comment",
        "F" => 4i64,
        "P" => page_id,
    });
    let reply_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![450.into(), 700.into(), 474.into(), 724.into()],
        "C" => vec![0.2f32.into(), 0.6f32.into(), 1.0f32.into()],
        "Contents" => Object::string_literal("Reply to original note"),
        "IRT" => note_id,
        "RT" => "R",
        "F" => 4i64,
        "P" => page_id,
    });

    let stamp_ap_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 140.into(), 50.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
            },
        },
        b"q 0.85 0.12 0.12 rg 0 0 140 50 re f 1 1 1 rg BT /F1 14 Tf 12 18 Td (APPROVED) Tj ET Q\n"
            .to_vec(),
    ));
    let stamp_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Stamp",
        "Rect" => vec![72.into(), 540.into(), 212.into(), 590.into()],
        "F" => 4i64,
        "P" => page_id,
        "AP" => dictionary! { "N" => stamp_ap_id },
    });

    let annots_arr_id = doc.add_object(Object::Array(vec![
        hl_id.into(),
        popup_id.into(),
        note_id.into(),
        reply_id.into(),
        stamp_id.into(),
    ]));

    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
            },
            "Contents" => content_id,
            "Annots" => annots_arr_id,
        }),
    );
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
    let mut base_bytes = Vec::new();
    doc.save_to(&mut base_bytes).unwrap();

    let mgr = DocumentManager::new();
    let src = mgr
        .open_bytes("annot_repeat.pdf", base_bytes)
        .expect("open source");

    // Also add RustPDF-native Highlight + Note (still zero form widgets!)
    mgr.add_page_annotation(
        &src.doc_id,
        0,
        &CreateAnnotationReq::Highlight {
            rects: vec![NormRect { x: 0.12, y: 0.42, w: 0.35, h: 0.04 }],
            color_rgba: [255, 220, 0, 170],
        },
    )
    .expect("add native highlight");
    mgr.add_page_annotation(
        &src.doc_id,
        0,
        &CreateAnnotationReq::Note {
            x: 0.72,
            y: 0.42,
            contents: "RustPDF native note".into(),
            color_rgba: [255, 160, 20, 255],
        },
    )
    .expect("add native note");

    let orig_annots = mgr.list_page_annotations(&src.doc_id, 0).expect("list orig");
    assert!(orig_annots.len() >= 7, "expected >= 7 annots, got {}", orig_annots.len());

    let render_page = |doc_id: &str, p_idx: usize| -> (u32, u32, Vec<u8>) {
        let raw = mgr.get_raw_bytes(doc_id).unwrap();
        with_pdfium(|api| {
            let d = OwnedDoc::from_bytes(api, raw, None)?;
            render_page_bgra(api, &d, p_idx, 1.0, 1200)
        })
        .unwrap()
    };
    let orig_px = render_page(&src.doc_id, 0);

    // Pick the same annotated page TWICE
    let combined = mgr
        .combine_pages_to_doc(
            &[
                CombinePage { doc_id: src.doc_id.clone(), page_index: 0, rotate_delta: 0 },
                CombinePage { doc_id: src.doc_id.clone(), page_index: 0, rotate_delta: 0 },
            ],
            "RepeatedAnnots.pdf",
        )
        .expect("combine repeated annots");
    assert_eq!(combined.page_count, 2);

    // 1. Structural checks via lopdf: /Annots arrays, annot dicts, /Popup, /Parent, /IRT, /P are independent;
    //    heavy /AP /N stream remains shared.
    {
        let comb_bytes = mgr.get_raw_bytes(&combined.doc_id).unwrap();
        let lo = Document::load_mem(&comb_bytes).expect("load combined with lopdf");
        let pages = lo.get_pages();
        let p1_id = *pages.get(&1).expect("page 1");
        let p2_id = *pages.get(&2).expect("page 2");

        let extract_page_annots = |pid: ObjectId| -> (Option<ObjectId>, Vec<ObjectId>) {
            let pd = lo.get_dictionary(pid).unwrap();
            let entry = pd.get(b"Annots").expect("page must have /Annots");
            let (arr_id, arr) = match entry {
                Object::Reference(id) => (Some(*id), lo.get_object(*id).unwrap().as_array().unwrap()),
                Object::Array(a) => (None, a),
                other => panic!("unexpected /Annots object: {other:?}"),
            };
            let ids = arr
                .iter()
                .filter_map(|o| o.as_reference().ok())
                .collect::<Vec<_>>();
            (arr_id, ids)
        };

        let (arr1_id, p1_annots) = extract_page_annots(p1_id);
        let (arr2_id, p2_annots) = extract_page_annots(p2_id);
        if let (Some(a1), Some(a2)) = (arr1_id, arr2_id) {
            assert_ne!(a1, a2, "page 1 and page 2 must not share the same /Annots array");
        }
        let p1_set: HashSet<ObjectId> = p1_annots.iter().copied().collect();
        let p2_set: HashSet<ObjectId> = p2_annots.iter().copied().collect();
        assert_eq!(p1_annots.len(), p2_annots.len(), "both copies must have same annot count");
        assert!(
            p1_set.is_disjoint(&p2_set),
            "page 1 and page 2 must not share any annotation ObjectId"
        );

        let mut p1_stamp_ap: Option<ObjectId> = None;
        let mut p2_stamp_ap: Option<ObjectId> = None;
        let mut found_p2_popup_link = false;
        let mut found_p2_irt_link = false;

        for (&pid, annots, own_set, is_p2) in [
            (&p1_id, &p1_annots, &p1_set, false),
            (&p2_id, &p2_annots, &p2_set, true),
        ] {
            for &aid in annots {
                let d = lo.get_dictionary(aid).unwrap();
                if let Ok(Object::Reference(p_ref)) = d.get(b"P") {
                    assert_eq!(*p_ref, pid, "annot {aid:?} /P must point to its own page {pid:?}");
                }
                if let Ok(Object::Reference(pop_id)) = d.get(b"Popup") {
                    assert!(
                        own_set.contains(pop_id),
                        "annot {aid:?} /Popup {pop_id:?} must belong to same page"
                    );
                    let pop_d = lo.get_dictionary(*pop_id).unwrap();
                    assert_eq!(
                        pop_d.get(b"Parent").ok().and_then(|o| o.as_reference().ok()),
                        Some(aid),
                        "popup {pop_id:?} /Parent must point back to its page's markup annot {aid:?}"
                    );
                    if is_p2 {
                        found_p2_popup_link = true;
                    }
                }
                if let Ok(Object::Reference(irt_id)) = d.get(b"IRT") {
                    assert!(
                        own_set.contains(irt_id),
                        "reply annot {aid:?} /IRT {irt_id:?} must point inside the same page"
                    );
                    if is_p2 {
                        found_p2_irt_link = true;
                    }
                }
                if d.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Stamp") {
                    let ap_n = d
                        .get(b"AP")
                        .ok()
                        .and_then(|o| match o {
                            Object::Dictionary(ad) => Some(ad),
                            Object::Reference(id) => lo.get_dictionary(*id).ok(),
                            _ => None,
                        })
                        .and_then(|ad| ad.get(b"N").ok())
                        .and_then(|o| o.as_reference().ok());
                    if is_p2 {
                        p2_stamp_ap = ap_n;
                    } else {
                        p1_stamp_ap = ap_n;
                    }
                }
            }
        }
        assert!(found_p2_popup_link, "page 2 must preserve linked /Popup <-> /Parent");
        assert!(found_p2_irt_link, "page 2 must preserve intra-page /IRT link");
        assert!(p1_stamp_ap.is_some(), "stamp /AP /N ref missing on page 1");
        assert_eq!(
            p1_stamp_ap, p2_stamp_ap,
            "heavy /AP /N appearance stream must remain shared between copies"
        );
    }

    // 2. Delete ALL annotations on copy 1 (page 0); copy 2 (page 1) must remain untouched!
    loop {
        let list = mgr.list_page_annotations(&combined.doc_id, 0).expect("list p0");
        if list.is_empty() {
            break;
        }
        mgr.delete_page_annotation(&combined.doc_id, 0, 0)
            .expect("delete annot on page 0");
    }

    assert!(
        mgr.list_page_annotations(&combined.doc_id, 0)
            .expect("list p0 after delete")
            .is_empty(),
        "page 0 should have 0 annotations after deleting all of them"
    );
    let p1_after = mgr
        .list_page_annotations(&combined.doc_id, 1)
        .expect("list p1 after delete on p0");
    assert_eq!(
        p1_after.len(),
        orig_annots.len(),
        "page 1 annotations must remain completely intact after deleting page 0 annotations"
    );
    assert!(
        p1_after
            .iter()
            .any(|a| a.contents.as_deref() == Some("Original note text")),
        "page 1 must keep original note contents"
    );
    assert!(
        p1_after
            .iter()
            .any(|a| a.contents.as_deref() == Some("RustPDF native note")),
        "page 1 must keep native note contents"
    );

    // 3. Pixel comparison: copy 2 matches original; copy 1 differs because annotations were removed
    let px0 = render_page(&combined.doc_id, 0);
    let px1 = render_page(&combined.doc_id, 1);

    let count_diff = |a: &(u32, u32, Vec<u8>), b: &(u32, u32, Vec<u8>)| -> (usize, usize) {
        assert_eq!((a.0, a.1), (b.0, b.1));
        let total = (a.0 as usize) * (a.1 as usize);
        let mut diff = 0usize;
        for (pa, pb) in a.2.as_chunks::<4>().0.iter().zip(b.2.as_chunks::<4>().0.iter()) {
            let d = (pa[0] as i32 - pb[0] as i32)
                .abs()
                .max((pa[1] as i32 - pb[1] as i32).abs())
                .max((pa[2] as i32 - pb[2] as i32).abs());
            if d > 8 {
                diff += 1;
            }
        }
        (diff, total)
    };

    let (diff_p1, total_p1) = count_diff(&orig_px, &px1);
    let ratio_p1 = (diff_p1 as f64) / (total_p1.max(1) as f64);
    assert!(
        ratio_p1 < 0.002,
        "copy 2 (page 1) must match original pixels after deleting copy 1 annotations: {diff_p1}/{total_p1} ({:.4}%)",
        ratio_p1 * 100.0
    );

    let (diff_p0, _) = count_diff(&orig_px, &px0);
    assert!(
        diff_p0 > 500,
        "copy 1 (page 0) should visibly differ from original after deleting annotations, got only {diff_p0} diff px"
    );
}

fn text_on_page(mgr: &DocumentManager, doc_id: &str, page: usize) -> String {
    mgr.extract_page_text(doc_id, page).expect("page text").trim().to_string()
}

#[test]
fn test_merge_keeps_the_listed_order_across_files_images_and_open_tabs() {
    let dir = std::env::temp_dir().join(format!("rustpdf_merge_order_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, labels: &[&str]| {
        let p = dir.join(name).to_string_lossy().to_string();
        std::fs::write(&p, build_text_pages_pdf(labels, &[])).unwrap();
        MergeInput::Pdf { path: p, password: None }
    };
    let ten = write("10.pdf", &["TEN_1", "TEN_2"]);
    let two = write("2.pdf", &["TWO_1"]);
    let one = write("1.pdf", &["ONE_1", "ONE_2", "ONE_3"]);
    let image = |name: &str, w: u32, h: u32| {
        let p = dir.join(name);
        image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 40])).save(&p).unwrap();
        MergeInput::Image { path: p.to_string_lossy().to_string(), width_pt: 595.0, height_pt: 842.0 }
    };
    let wide = image("wide.png", 400, 200);
    let tall = image("tall.png", 200, 400);

    let mgr = DocumentManager::new();
    let tab = mgr.open_bytes("tab.pdf", build_text_pages_pdf(&["TAB_1", "TAB_2"], &[])).unwrap();
    mgr.delete_pages(&tab.doc_id, &[0]).expect("unsaved edit");
    let tab_input = MergeInput::Doc { doc_id: tab.doc_id.clone() };

    let run = |inputs: &[MergeInput], flatten: Option<u32>| {
        mgr.merge_files_to_doc(inputs, flatten, "Merged.pdf").expect("merge")
    };
    let texts = |id: &str, n: usize| (0..n).map(|i| text_on_page(&mgr, id, i)).collect::<Vec<_>>();

    let list = [ten.clone(), wide, one.clone(), tab_input, tall, two.clone(), ten.clone()];
    let out = run(&list, None);
    assert!(out.dirty && out.file_path.is_none());
    assert_eq!(
        texts(&out.doc_id, out.page_count),
        ["TEN_1", "TEN_2", "", "ONE_1", "ONE_2", "ONE_3", "TAB_2", "", "TWO_1", "TEN_1", "TEN_2"]
    );
    assert!(out.pages[2].width_pt > out.pages[2].height_pt, "a wide image gets a landscape page");
    assert!(out.pages[7].width_pt < out.pages[7].height_pt, "a tall image keeps the portrait page");

    let swapped = run(&[two, one, ten], None);
    assert_eq!(
        texts(&swapped.doc_id, swapped.page_count),
        ["TWO_1", "ONE_1", "ONE_2", "ONE_3", "TEN_1", "TEN_2"]
    );
    assert_eq!(run(&list, Some(100)).page_count, 11);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_merge_uses_unsaved_edits_and_passwords_and_names_the_bad_file() {
    let dir = std::env::temp_dir().join(format!("rustpdf_merge_pw_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |n: &str| dir.join(n).to_string_lossy().to_string();
    let mgr = DocumentManager::new();

    std::fs::write(path("open.pdf"), build_text_pages_pdf(&["OLD_1", "KEPT_2"], &[])).unwrap();
    let open = mgr.open_pdf(&path("open.pdf"), None).unwrap();
    mgr.delete_pages(&open.doc_id, &[0]).unwrap();

    let secret = mgr.open_bytes("s.pdf", build_text_pages_pdf(&["SECRET_1"], &[])).unwrap();
    mgr.set_doc_password(&secret.doc_id, Some("mk123".into())).expect("protect");
    std::fs::write(path("secret.pdf"), mgr.get_raw_bytes(&secret.doc_id).unwrap()).unwrap();

    let pdf = |n: &str, pw: Option<&str>| MergeInput::Pdf { path: path(n), password: pw.map(String::from) };
    for wrong in [None, Some(""), Some("sai")] {
        let probe = mgr.probe_merge_input(&pdf("secret.pdf", wrong)).unwrap();
        assert!(probe.needs_password && probe.is_encrypted, "{wrong:?}");
    }
    let probe = mgr.probe_merge_input(&pdf("secret.pdf", Some("mk123"))).unwrap();
    assert!(!probe.needs_password && probe.is_encrypted && probe.page_count == 1);
    assert!(!mgr.merge_input_thumb(&pdf("secret.pdf", Some("mk123")), 120).unwrap().is_empty());

    let out = mgr
        .merge_files_to_doc(&[pdf("open.pdf", None), pdf("secret.pdf", Some("mk123"))], None, "M.pdf")
        .expect("merge");
    assert!(out.is_encrypted, "the result stays protected");
    assert_eq!(out.page_count, 2);
    assert_eq!(text_on_page(&mgr, &out.doc_id, 0), "KEPT_2");
    assert_eq!(text_on_page(&mgr, &out.doc_id, 1), "SECRET_1");

    std::fs::write(path("broken.pdf"), b"not a pdf").unwrap();
    assert!(mgr.probe_merge_input(&pdf("broken.pdf", None)).is_err());
    let err = mgr
        .merge_files_to_doc(&[pdf("open.pdf", None), pdf("broken.pdf", None)], None, "M.pdf")
        .unwrap_err();
    assert!(err.to_string().contains("broken.pdf"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every open document and undo step keeps its own copy of the file, so spare capacity left over from
/// writing it would double the memory a large PDF needs.
#[test]
fn test_edits_keep_no_spare_memory_in_document_and_undo_bytes() {
    use lopdf::{Dictionary, Document, Object, Stream};
    let mgr = DocumentManager::new();
    let blank = mgr.create_blank_pdf(595.0, 842.0).unwrap();
    let mut doc = Document::load_mem(&mgr.get_raw_bytes(&blank.doc_id).unwrap()).unwrap();
    // Just above a power of two, where a buffer that grows by doubling wastes the most
    let mut seed = 1u32;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    })
    .take((1 << 22) + 4096)
    .collect();
    let id = doc.add_object(Stream::new(Dictionary::new(), noise));
    let page = doc.get_pages()[&1];
    doc.get_dictionary_mut(page).unwrap().set("PieceInfo", Object::Reference(id));
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();

    let id = mgr.open_bytes("large.pdf", bytes).unwrap().doc_id;
    mgr.rotate_pages(&id, &[0], 1).unwrap();
    mgr.set_doc_password(&id, Some("secret".into())).unwrap();
    mgr.rotate_pages(&id, &[0], 1).unwrap();
    mgr.set_doc_password(&id, None).unwrap();
    mgr.rotate_pages(&id, &[0], 1).unwrap();

    let sessions = mgr.sessions.lock().unwrap();
    let s = &sessions[&id];
    assert_eq!(s.undo_stack.len(), 5);
    for (i, b) in s.undo_stack.iter().map(|u| &u.bytes).chain([&s.bytes]).enumerate() {
        assert!(b.len() > 1 << 22, "step {i} lost content: {} bytes", b.len());
        let spare = b.capacity() - b.len();
        assert!(spare < b.len() / 16, "step {i}: {spare} spare bytes for {}", b.len());
    }
}
