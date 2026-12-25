use crate::compress::{
    collect_page_xobjects, decode_image_stream, encode_jpeg_moz, resolve_colorspace, DecodedPixels,
};
use crate::image_decode::decode_image_to_rgba;
use crate::pdfium_ffi::{with_pdfium, OwnedDoc};
use crate::render::render_page_bgra;
use crate::scan_clean::detect_scanned_pages;
use crate::types::{CompressPreset, MergeInput, NormRect, OrganizeStep, ScanCleanOptions};
use crate::DocumentManager;
use image::{ImageBuffer, Rgb, RgbImage, Rgba, RgbaImage};
use lopdf::{Document as LopdfDoc, Object as LopdfObject, Stream as LopdfStream};
use mozjpeg_rs::{Encoder as MozEncoder, Preset as MozPreset};
use std::io::Cursor;

/// Draw a 64x40 landscape image with 4 distinct coloured quadrants:
/// TL = Red, TR = Green, BL = Blue, BR = Yellow.
fn make_quadrant_rgb(w: u32, h: u32) -> RgbImage {
    ImageBuffer::from_fn(w, h, |x, y| {
        match (x >= w / 2, y >= h / 2) {
            (false, false) => Rgb([230, 30, 30]),  // TL: Red
            (true, false) => Rgb([30, 210, 40]),   // TR: Green
            (false, true) => Rgb([30, 60, 230]),   // BL: Blue
            (true, true) => Rgb([235, 220, 30]),   // BR: Yellow
        }
    })
}

/// Transform an upright visual image into the raw stored layout for a given EXIF orientation (1..=8),
/// so that applying EXIF orientation recovers the upright visual image.
fn inverse_exif_orientation(img: &RgbImage, orientation: u16) -> RgbImage {
    let (w, h) = img.dimensions();
    match orientation {
        1 => img.clone(),
        2 => image::imageops::flip_horizontal(img),
        3 => image::imageops::rotate180(img),
        4 => image::imageops::flip_vertical(img),
        5 => {
            // Transpose: stored (x, y) of size (h, w) = visual (y, x)
            ImageBuffer::from_fn(h, w, |x, y| *img.get_pixel(y, x))
        }
        6 => {
            // Visual is 90° CW of stored => stored is 270° CW (90° CCW) of visual
            image::imageops::rotate270(img)
        }
        7 => {
            // Transverse: stored (x, y) of size (h, w) = visual (w - 1 - y, h - 1 - x)
            ImageBuffer::from_fn(h, w, |x, y| *img.get_pixel(w - 1 - y, h - 1 - x))
        }
        8 => {
            // Visual is 270° CW (90° CCW) of stored => stored is 90° CW of visual
            image::imageops::rotate90(img)
        }
        _ => img.clone(),
    }
}

fn encode_baseline_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgb8)
        .expect("encode jpeg");
    out
}

/// Build an EXIF APP1 segment containing only the Orientation tag (0x0112).
fn build_exif_app1(orientation: u16, big_endian: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(b"Exif\0\0");
    if big_endian {
        payload.extend_from_slice(b"MM");
        payload.extend_from_slice(&42u16.to_be_bytes());
        payload.extend_from_slice(&8u32.to_be_bytes());
        payload.extend_from_slice(&1u16.to_be_bytes()); // 1 IFD entry
        payload.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
        payload.extend_from_slice(&3u16.to_be_bytes()); // SHORT
        payload.extend_from_slice(&1u32.to_be_bytes()); // count = 1
        payload.extend_from_slice(&orientation.to_be_bytes());
        payload.extend_from_slice(&0u16.to_be_bytes()); // pad
        payload.extend_from_slice(&0u32.to_be_bytes()); // next IFD = 0
    } else {
        payload.extend_from_slice(b"II");
        payload.extend_from_slice(&42u16.to_le_bytes());
        payload.extend_from_slice(&8u32.to_le_bytes());
        payload.extend_from_slice(&1u16.to_le_bytes()); // 1 IFD entry
        payload.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
        payload.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        payload.extend_from_slice(&1u32.to_le_bytes()); // count = 1
        payload.extend_from_slice(&orientation.to_le_bytes());
        payload.extend_from_slice(&0u16.to_le_bytes()); // pad
        payload.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
    }

    let seg_len = (payload.len() + 2) as u16;
    let mut seg = Vec::with_capacity(2 + seg_len as usize);
    seg.extend_from_slice(&[0xFF, 0xE1]);
    seg.extend_from_slice(&seg_len.to_be_bytes());
    seg.extend_from_slice(&payload);
    seg
}

fn inject_after_soi(jpeg: &[u8], segments: &[u8]) -> Vec<u8> {
    assert!(jpeg.starts_with(&[0xFF, 0xD8]), "valid JPEG SOI");
    let mut out = Vec::with_capacity(jpeg.len() + segments.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    out.extend_from_slice(segments);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn make_oriented_jpeg(orientation: u16, big_endian: bool) -> Vec<u8> {
    let upright = make_quadrant_rgb(64, 40);
    let stored = inverse_exif_orientation(&upright, orientation);
    let raw_jpg = encode_baseline_jpeg(&stored, 95);
    let exif = build_exif_app1(orientation, big_endian);
    inject_after_soi(&raw_jpg, &exif)
}

fn assert_red(px: [u8; 4], ctx: &str) {
    assert!(
        px[0] > 170 && px[1] < 90 && px[2] < 90,
        "{ctx}: expected Red, got RGBA {:?}",
        px
    );
}

fn assert_green(px: [u8; 4], ctx: &str) {
    assert!(
        px[1] > 150 && px[0] < 90 && px[2] < 100,
        "{ctx}: expected Green, got RGBA {:?}",
        px
    );
}

fn assert_blue(px: [u8; 4], ctx: &str) {
    assert!(
        px[2] > 170 && px[0] < 90 && px[1] < 110,
        "{ctx}: expected Blue, got RGBA {:?}",
        px
    );
}

fn assert_yellow(px: [u8; 4], ctx: &str) {
    assert!(
        px[0] > 170 && px[1] > 160 && px[2] < 90,
        "{ctx}: expected Yellow, got RGBA {:?}",
        px
    );
}

fn assert_quadrants_rgba(rgba: &RgbaImage, label: &str) {
    let (w, h) = rgba.dimensions();
    assert!(
        w > h,
        "{label}: expected landscape width > height, got {w}x{h}"
    );
    let qx1 = w / 4;
    let qx2 = (w * 3) / 4;
    let qy1 = h / 4;
    let qy2 = (h * 3) / 4;
    assert_red(rgba.get_pixel(qx1, qy1).0, &format!("{label} TL"));
    assert_green(rgba.get_pixel(qx2, qy1).0, &format!("{label} TR"));
    assert_blue(rgba.get_pixel(qx1, qy2).0, &format!("{label} BL"));
    assert_yellow(rgba.get_pixel(qx2, qy2).0, &format!("{label} BR"));
}

fn render_first_page_rgba(pdf_bytes: &[u8]) -> RgbaImage {
    let (w, h, bgra) = with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, pdf_bytes.to_vec(), None)?;
        render_page_bgra(api, &doc, 0, 1.0, 400)
    })
    .expect("render page");
    let mut rgba = bgra;
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    RgbaImage::from_raw(w, h, rgba).expect("rgba buffer")
}

#[test]
fn test_exif_all_8_orientations_decode_thumb_and_pdf_page() {
    let dir = std::env::temp_dir().join(format!("rustpdf_exif8_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    for orientation in 1u16..=8 {
        let jpeg = make_oriented_jpeg(orientation, orientation % 2 == 0);
        let label = format!("exif_orient_{orientation}");

        // 1. decode_image_to_rgba
        let decoded = decode_image_to_rgba(&jpeg)
            .unwrap_or_else(|e| panic!("{label} decode failed: {e}"));
        assert_eq!(decoded.dimensions(), (64, 40), "{label} decoded dims");
        assert_quadrants_rgba(&decoded, &format!("{label} decode"));

        // Write to temp file for thumbnail and PDF page checks
        let jpg_path = dir.join(format!("o{orientation}.jpg"));
        std::fs::write(&jpg_path, &jpeg).unwrap();

        // 2. read_image_thumb_png must match the upright orientation
        let thumb_png = mgr
            .read_image_thumb_png(&jpg_path.to_string_lossy(), 128)
            .unwrap_or_else(|e| panic!("{label} thumb failed: {e}"));
        let thumb_rgba = image::load_from_memory(&thumb_png)
            .expect("decode thumb png")
            .to_rgba8();
        assert_quadrants_rgba(&thumb_rgba, &format!("{label} thumb"));

        // 3. Rendered PDF page created via organize_pages must match the upright orientation
        let blank = mgr.create_blank_pdf(320.0, 200.0).expect("blank");
        let updated = mgr
            .organize_pages(
                &blank.doc_id,
                &[OrganizeStep::ExternalImagePage {
                    path: jpg_path.to_string_lossy().to_string(),
                    width_pt: 320.0,
                    height_pt: 200.0,
                    rotate_delta: 0,
                }],
            )
            .unwrap_or_else(|e| panic!("{label} organize_pages failed: {e}"));
        let pdf_bytes = mgr.get_raw_bytes(&updated.doc_id).expect("raw bytes");
        let rendered = render_first_page_rgba(&pdf_bytes);
        // Image is centered inside 320x200 page with small margin; sample inside the central image area
        let (rw, rh) = rendered.dimensions();
        assert_red(
            rendered.get_pixel(rw / 3, rh / 3).0,
            &format!("{label} pdf TL"),
        );
        assert_green(
            rendered.get_pixel((rw * 2) / 3, rh / 3).0,
            &format!("{label} pdf TR"),
        );
        assert_blue(
            rendered.get_pixel(rw / 3, (rh * 2) / 3).0,
            &format!("{label} pdf BL"),
        );
        assert_yellow(
            rendered.get_pixel((rw * 2) / 3, (rh * 2) / 3).0,
            &format!("{label} pdf BR"),
        );
        mgr.close_doc(&blank.doc_id);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_exif_missing_corrupt_and_out_of_range_keep_original() {
    let upright = make_quadrant_rgb(64, 40);
    let plain_jpg = encode_baseline_jpeg(&upright, 95);

    // 1. No EXIF tag
    let d0 = decode_image_to_rgba(&plain_jpg).expect("no exif");
    assert_eq!(d0.dimensions(), (64, 40));
    assert_quadrants_rgba(&d0, "no_exif");

    // 2. Out-of-range EXIF orientation values: 0, 9, 255, 65535
    for bad_val in [0u16, 9, 255, 65535] {
        let exif = build_exif_app1(bad_val, false);
        let jpg = inject_after_soi(&plain_jpg, &exif);
        let dec = decode_image_to_rgba(&jpg)
            .unwrap_or_else(|e| panic!("orientation {bad_val} should decode cleanly: {e}"));
        assert_eq!(dec.dimensions(), (64, 40), "bad_val={bad_val} dims");
        assert_quadrants_rgba(&dec, &format!("bad_val_{bad_val}"));
    }

    // 3. Corrupt / truncated APP1 EXIF payloads
    let corrupt_payloads: &[&[u8]] = &[
        b"Exif\0\0",
        b"Exif\0\0XX\x00\x00",
        b"Exif\0\0II\x2a\x00\xFF\xFF\xFF\xFF",
        b"Exif\0\0MM\x00\x2a\x00\x00\x00\x08\x00\x05\x01\x12",
    ];
    for (idx, payload) in corrupt_payloads.iter().enumerate() {
        let seg_len = (payload.len() + 2) as u16;
        let mut seg = Vec::with_capacity(2 + seg_len as usize);
        seg.extend_from_slice(&[0xFF, 0xE1]);
        seg.extend_from_slice(&seg_len.to_be_bytes());
        seg.extend_from_slice(payload);
        let jpg = inject_after_soi(&plain_jpg, &seg);
        let dec = decode_image_to_rgba(&jpg)
            .unwrap_or_else(|e| panic!("corrupt exif #{idx} should still decode: {e}"));
        assert_eq!(dec.dimensions(), (64, 40));
        assert_quadrants_rgba(&dec, &format!("corrupt_exif_{idx}"));
    }

    // 4. PNG with eXIf chunk (Orientation 6) and WebP with EXIF chunk (Orientation 6)
    let png_o6 = make_oriented_png_exif(6);
    let dec_png = decode_image_to_rgba(&png_o6).expect("decode png with eXIf");
    assert_eq!(dec_png.dimensions(), (64, 40), "png eXIf orient 6 dims");
    assert_quadrants_rgba(&dec_png, "png_exif_o6");

    let webp_o6 = make_oriented_webp_exif(6);
    let dec_webp = decode_image_to_rgba(&webp_o6).expect("decode webp with EXIF");
    assert_eq!(dec_webp.dimensions(), (64, 40), "webp EXIF orient 6 dims");
    assert_quadrants_rgba(&dec_webp, "webp_exif_o6");

    // 5. TIFF with Orientation tag 6
    let tiff_o6 = make_oriented_tiff(6);
    let dec_tiff = decode_image_to_rgba(&tiff_o6).expect("decode oriented tiff");
    assert_eq!(dec_tiff.dimensions(), (64, 40), "tiff orient 6 dims");
    assert_quadrants_rgba(&dec_tiff, "tiff_o6");
}

fn build_exif_tiff_payload(orientation: u16, big_endian: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    if big_endian {
        payload.extend_from_slice(b"MM");
        payload.extend_from_slice(&42u16.to_be_bytes());
        payload.extend_from_slice(&8u32.to_be_bytes());
        payload.extend_from_slice(&1u16.to_be_bytes());
        payload.extend_from_slice(&0x0112u16.to_be_bytes());
        payload.extend_from_slice(&3u16.to_be_bytes());
        payload.extend_from_slice(&1u32.to_be_bytes());
        payload.extend_from_slice(&orientation.to_be_bytes());
        payload.extend_from_slice(&0u16.to_be_bytes());
        payload.extend_from_slice(&0u32.to_be_bytes());
    } else {
        payload.extend_from_slice(b"II");
        payload.extend_from_slice(&42u16.to_le_bytes());
        payload.extend_from_slice(&8u32.to_le_bytes());
        payload.extend_from_slice(&1u16.to_le_bytes());
        payload.extend_from_slice(&0x0112u16.to_le_bytes());
        payload.extend_from_slice(&3u16.to_le_bytes());
        payload.extend_from_slice(&1u32.to_le_bytes());
        payload.extend_from_slice(&orientation.to_le_bytes());
        payload.extend_from_slice(&0u16.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes());
    }
    payload
}

fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn make_oriented_png_exif(orientation: u16) -> Vec<u8> {
    let upright = make_quadrant_rgb(64, 40);
    let stored = inverse_exif_orientation(&upright, orientation);
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(stored)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode png");
    // Insert eXIf chunk right after IHDR (8-byte sig + 4 len + 4 "IHDR" + 13 data + 4 crc = 33 bytes)
    let exif_tiff = build_exif_tiff_payload(orientation, false);
    let mut out = Vec::with_capacity(png.len() + exif_tiff.len() + 12);
    out.extend_from_slice(&png[..33]);
    out.extend_from_slice(&(exif_tiff.len() as u32).to_be_bytes());
    out.extend_from_slice(b"eXIf");
    out.extend_from_slice(&exif_tiff);
    out.extend_from_slice(&png_crc32(b"eXIf", &exif_tiff).to_be_bytes());
    out.extend_from_slice(&png[33..]);
    out
}

fn make_oriented_webp_exif(orientation: u16) -> Vec<u8> {
    let upright = make_quadrant_rgb(64, 40);
    let stored = inverse_exif_orientation(&upright, orientation);
    let (sw, sh) = stored.dimensions();
    let mut plain_webp = Vec::new();
    image::DynamicImage::ImageRgb8(stored)
        .write_to(&mut Cursor::new(&mut plain_webp), image::ImageFormat::WebP)
        .expect("encode webp");
    // plain_webp is RIFF + size(4) + WEBP + VP8L chunk (starts at offset 12)
    assert_eq!(&plain_webp[0..4], b"RIFF");
    assert_eq!(&plain_webp[8..12], b"WEBP");
    let vp8l_chunk = &plain_webp[12..];

    let exif_tiff = build_exif_tiff_payload(orientation, false);
    // Build VP8X chunk: 10 bytes payload: flags(1 byte, bit 3 = EXIF = 0x08), 3 zero bytes, (w-1) 24-bit LE, (h-1) 24-bit LE
    let mut vp8x_payload = [0u8; 10];
    vp8x_payload[0] = 0x08; // EXIF flag
    let wm1 = sw - 1;
    let hm1 = sh - 1;
    vp8x_payload[4] = (wm1 & 0xFF) as u8;
    vp8x_payload[5] = ((wm1 >> 8) & 0xFF) as u8;
    vp8x_payload[6] = ((wm1 >> 16) & 0xFF) as u8;
    vp8x_payload[7] = (hm1 & 0xFF) as u8;
    vp8x_payload[8] = ((hm1 >> 8) & 0xFF) as u8;
    vp8x_payload[9] = ((hm1 >> 16) & 0xFF) as u8;

    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    body.extend_from_slice(b"VP8X");
    body.extend_from_slice(&10u32.to_le_bytes());
    body.extend_from_slice(&vp8x_payload);
    body.extend_from_slice(vp8l_chunk);
    if vp8l_chunk.len() % 2 == 1 {
        body.push(0);
    }
    body.extend_from_slice(b"EXIF");
    body.extend_from_slice(&(exif_tiff.len() as u32).to_le_bytes());
    body.extend_from_slice(&exif_tiff);
    if exif_tiff.len() % 2 == 1 {
        body.push(0);
    }

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn make_oriented_tiff(orientation: u16) -> Vec<u8> {
    let upright = make_quadrant_rgb(64, 40);
    let stored = inverse_exif_orientation(&upright, orientation);
    let (w, h) = stored.dimensions();
    let pixels = stored.into_raw();
    // Minimal uncompressed RGB TIFF (little-endian) with Orientation tag (0x0112)
    // Header (8) + IFD (2 + 9*12 + 4 = 114) + BitsPerSample (6) = 128, pixels start at 128
    let bps_off: u32 = 8 + 2 + 9 * 12 + 4;
    let strip_off: u32 = bps_off + 6;
    let mut out = Vec::with_capacity(strip_off as usize + pixels.len());
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&9u16.to_le_bytes()); // 9 tags, sorted ascending by tag ID
    let mut push_tag = |tag: u16, typ: u16, count: u32, val: u32| {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&val.to_le_bytes());
    };
    push_tag(256, 4, 1, w); // ImageWidth (LONG)
    push_tag(257, 4, 1, h); // ImageLength (LONG)
    push_tag(258, 3, 3, bps_off); // BitsPerSample = [8, 8, 8]
    push_tag(259, 3, 1, 1); // Compression = None
    push_tag(262, 3, 1, 2); // PhotometricInterpretation = RGB
    push_tag(273, 4, 1, strip_off); // StripOffsets
    push_tag(274, 3, 1, orientation as u32); // Orientation
    push_tag(277, 3, 1, 3); // SamplesPerPixel = 3
    push_tag(279, 4, 1, pixels.len() as u32); // StripByteCounts
    out.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&pixels);
    out
}

#[cfg(windows)]
#[test]
fn test_wic_branch_exif_orientation_behavior() {
    // Verify WIC fallback directly on EXIF Orientation 1..=8 JPEGs
    for orientation in 1u16..=8 {
        let jpeg = make_oriented_jpeg(orientation, false);
        let decoded = crate::image_decode::decode_with_windows_wic_for_test(&jpeg)
            .unwrap_or_else(|e| panic!("WIC decode orientation {orientation} failed: {e}"));
        assert_eq!(
            decoded.dimensions(),
            (64, 40),
            "WIC orientation {orientation} dims (actual {:?})",
            decoded.dimensions()
        );
        assert_quadrants_rgba(&decoded, &format!("wic_orient_{orientation}"));
    }

    // Verify WIC handles out-of-range and truncated EXIF without failing
    let upright = make_quadrant_rgb(64, 40);
    let plain_jpg = encode_baseline_jpeg(&upright, 95);
    for bad_val in [0u16, 9, 255] {
        let jpg = inject_after_soi(&plain_jpg, &build_exif_app1(bad_val, false));
        let dec = crate::image_decode::decode_with_windows_wic_for_test(&jpg)
            .unwrap_or_else(|e| panic!("WIC bad orientation {bad_val} failed: {e}"));
        assert_eq!(dec.dimensions(), (64, 40));
        assert_quadrants_rgba(&dec, &format!("wic_bad_{bad_val}"));
    }
}

fn page_image_streams(pdf_bytes: &[u8], page_index: usize) -> Vec<(LopdfDoc, LopdfStream)> {
    let doc = LopdfDoc::load_mem(pdf_bytes).expect("lopdf load");
    let pages = doc.get_pages();
    let page_id = *pages
        .get(&((page_index + 1) as u32))
        .expect("page exists in lopdf");
    let xobjs = collect_page_xobjects(&doc, page_id);
    let mut out = Vec::new();
    for (_name, id) in xobjs {
        if let Ok(LopdfObject::Stream(s)) = doc.get_object(id) {
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image".as_slice()) {
                out.push((doc.clone(), s.clone()));
            }
        }
    }
    out
}

fn encode_png_fast_rgb(img: &RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::NoFilter,
    );
    image::ImageEncoder::write_image(
        enc,
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgb8,
    )
    .expect("encode fast rgb png");
    out
}

fn encode_png_rgba(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode rgba png");
    out
}

/// Build a synthetic 3000x4000 scanned-document-like RGB image (bright paper with dark text-like bars).
fn make_synthetic_scan_page_3000x4000() -> RgbImage {
    let w = 3000u32;
    let h = 4000u32;
    let mut raw = vec![246u8; (w as usize) * (h as usize) * 3];
    // Draw 28 horizontal dark "text lines" separated by whitespace so it looks like a printed document
    for line in 0..28u32 {
        let y0 = 320 + line * 115;
        for y in y0..(y0 + 26) {
            let row_off = (y as usize) * (w as usize) * 3;
            // Multiple "words" per line with gaps
            for word in 0..8u32 {
                let x0 = 260 + word * 310;
                let x1 = (x0 + 210).min(w - 220);
                for x in x0..x1 {
                    let o = row_off + (x as usize) * 3;
                    raw[o] = 28;
                    raw[o + 1] = 28;
                    raw[o + 2] = 30;
                }
            }
        }
    }
    RgbImage::from_raw(w, h, raw).expect("3000x4000 rgb")
}

#[test]
fn test_opaque_images_omit_smask_and_preserve_pixels_across_all_three_entry_points() {
    let dir = std::env::temp_dir().join(format!("rustpdf_opaque_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    // Opaque PNG with exact varied RGB pixels (including RGBA PNG whose alpha is all 255)
    let opaque_rgba = ImageBuffer::from_fn(48, 32, |x, y| {
        Rgba([
            ((x * 5 + 17) % 256) as u8,
            ((y * 7 + 43) % 256) as u8,
            (((x + y) * 3 + 91) % 256) as u8,
            255,
        ])
    });
    let opaque_png = encode_png_rgba(&opaque_rgba);
    let opaque_path = dir.join("opaque.png");
    std::fs::write(&opaque_path, &opaque_png).unwrap();

    // Transparent PNG (left half alpha=0, right half alpha=255 solid red)
    let trans_rgba = ImageBuffer::from_fn(48, 32, |x, _y| {
        if x < 24 {
            Rgba([0, 0, 0, 0])
        } else {
            Rgba([220, 20, 20, 255])
        }
    });
    let trans_png = encode_png_rgba(&trans_rgba);
    let trans_path = dir.join("trans.png");
    std::fs::write(&trans_path, &trans_png).unwrap();

    // 1. append_image_page (via organize_pages) with opaque PNG -> NO /SMask and exact pixels
    let blank = mgr.create_blank_pdf(400.0, 400.0).expect("blank");
    mgr.organize_pages(
        &blank.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: opaque_path.to_string_lossy().to_string(),
            width_pt: 400.0,
            height_pt: 400.0,
            rotate_delta: 0,
        }],
    )
    .expect("append opaque png");
    let pdf1 = mgr.get_raw_bytes(&blank.doc_id).expect("bytes 1");
    let imgs1 = page_image_streams(&pdf1, 0);
    assert_eq!(imgs1.len(), 1);
    assert!(
        !imgs1[0].1.dict.has(b"SMask"),
        "append_image_page opaque PNG must not emit /SMask"
    );
    let cs = resolve_colorspace(&imgs1[0].0, &imgs1[0].1.dict).expect("colorspace");
    let decoded = decode_image_stream(&imgs1[0].0, &imgs1[0].1, 48, 32, &cs).expect("decode");
    let DecodedPixels::Rgb(rgb) = decoded else {
        panic!("expected RGB decoded pixels for opaque PNG");
    };
    let expected_rgb: Vec<u8> = opaque_rgba
        .pixels()
        .flat_map(|p| [p.0[0], p.0[1], p.0[2]])
        .collect();
    assert_eq!(rgb, expected_rgb, "opaque PNG pixels must stay bit-exact");
    mgr.close_doc(&blank.doc_id);

    // 2. insert_image_object with opaque PNG -> NO /SMask
    let d2 = mgr.create_blank_pdf(400.0, 400.0).expect("blank 2");
    mgr.insert_image_object(
        &d2.doc_id,
        0,
        &opaque_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        },
    )
    .expect("insert opaque png");
    let pdf2 = mgr.get_raw_bytes(&d2.doc_id).expect("bytes 2");
    let imgs2 = page_image_streams(&pdf2, 0);
    assert_eq!(imgs2.len(), 1);
    assert!(
        !imgs2[0].1.dict.has(b"SMask"),
        "insert_image_object opaque PNG must not emit /SMask"
    );
    mgr.close_doc(&d2.doc_id);

    // 3. Transparent PNG keeps /SMask and remains see-through over a blue rectangle;
    //    then replace_image_object with opaque PNG drops /SMask!
    let d3 = mgr.create_blank_pdf(400.0, 400.0).expect("blank 3");
    // Draw a solid blue background rect covering the whole page
    mgr.insert_rect_object(
        &d3.doc_id,
        0,
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
        [20, 60, 230, 255],
        [20, 60, 230, 255],
        0.0,
    )
    .expect("blue bg");
    mgr.insert_image_object(
        &d3.doc_id,
        0,
        &trans_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        },
    )
    .expect("insert transparent png");
    let pdf3_trans = mgr.get_raw_bytes(&d3.doc_id).expect("bytes 3 trans");
    let imgs3_trans = page_image_streams(&pdf3_trans, 0);
    assert_eq!(imgs3_trans.len(), 1);
    assert!(
        imgs3_trans[0].1.dict.has(b"SMask"),
        "transparent PNG must keep /SMask"
    );
    let rendered_trans = render_first_page_rgba(&pdf3_trans);
    let (rw, rh) = rendered_trans.dimensions();
    // Left half of transparent PNG (x ~ 0.30, y ~ 0.50) must show blue background through alpha=0
    assert_blue(
        rendered_trans.get_pixel((rw * 30) / 100, rh / 2).0,
        "transparent PNG left half see-through",
    );
    // Right half of transparent PNG (x ~ 0.70, y ~ 0.50) must show red opaque half
    assert_red(
        rendered_trans.get_pixel((rw * 70) / 100, rh / 2).0,
        "transparent PNG right half solid red",
    );

    // Now replace that transparent image object with the opaque PNG -> /SMask must disappear
    let objs = mgr.list_page_objects(&d3.doc_id, 0).expect("list objs");
    let img_obj_idx = objs
        .iter()
        .find(|o| o.obj_type == "image")
        .expect("image object")
        .index;
    mgr.replace_image_object(&d3.doc_id, 0, img_obj_idx, &opaque_path.to_string_lossy())
        .expect("replace transparent with opaque");
    let pdf3_opaque = mgr.get_raw_bytes(&d3.doc_id).expect("bytes 3 opaque");
    let imgs3_opaque = page_image_streams(&pdf3_opaque, 0);
    assert_eq!(imgs3_opaque.len(), 1);
    assert!(
        !imgs3_opaque[0].1.dict.has(b"SMask"),
        "replace_image_object with opaque PNG must not keep /SMask"
    );
    mgr.close_doc(&d3.doc_id);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_3000x4000_jpeg_png_webp_detected_cleaned_and_undone_via_organize_and_merge() {
    let dir = std::env::temp_dir().join(format!("rustpdf_scan3k4k_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    let scan_img = make_synthetic_scan_page_3000x4000();

    let jpg_bytes = encode_baseline_jpeg(&scan_img, 85);
    let jpg_path = dir.join("scan.jpg");
    std::fs::write(&jpg_path, &jpg_bytes).unwrap();

    let png_path = dir.join("scan.png");
    std::fs::write(&png_path, encode_png_fast_rgb(&scan_img)).unwrap();

    let webp_path = dir.join("scan.webp");
    {
        let mut wbuf = Vec::new();
        image::DynamicImage::ImageRgb8(scan_img)
            .write_to(&mut Cursor::new(&mut wbuf), image::ImageFormat::WebP)
            .expect("encode webp");
        std::fs::write(&webp_path, &wbuf).unwrap();
    }

    let mgr = DocumentManager::new();
    let cases = [
        ("jpeg", jpg_path.to_string_lossy().to_string()),
        ("png", png_path.to_string_lossy().to_string()),
        ("webp", webp_path.to_string_lossy().to_string()),
    ];

    for (kind, path) in &cases {
        // Path A: organize_pages
        let blank = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
        mgr.organize_pages(
            &blank.doc_id,
            &[OrganizeStep::ExternalImagePage {
                path: path.clone(),
                width_pt: 595.28,
                height_pt: 841.89,
                rotate_delta: 0,
            }],
        )
        .unwrap_or_else(|e| panic!("organize_pages {kind}: {e}"));

        let bytes_before = mgr.get_raw_bytes(&blank.doc_id).expect("raw before");
        if *kind == "jpeg" {
            assert!(
                bytes_before.len() <= (jpg_bytes.len() * 105) / 100,
                "3000x4000 JPEG PDF {} must not exceed 105% of JPEG {}",
                bytes_before.len(),
                jpg_bytes.len()
            );
        }
        let detected = detect_scanned_pages(&bytes_before)
            .unwrap_or_else(|e| panic!("detect_scanned_pages organize {kind}: {e}"));
        assert_eq!(
            detected.len(),
            1,
            "organize_pages {kind} 3000x4000 page must be detected as scan"
        );
        assert_eq!(detected[0].page_index, 0);
        assert_eq!((detected[0].width_px, detected[0].height_px), (3000, 4000));
        assert!(!detected[0].photo_like, "{kind} scan page should not be photo_like");

        let clean_res = mgr
            .clean_scanned_pages(
                &blank.doc_id,
                &ScanCleanOptions::default(),
                &std::sync::atomic::AtomicBool::new(false),
                |_| {},
            )
            .unwrap_or_else(|e| panic!("clean_scanned_pages organize {kind}: {e}"));
        assert_eq!(
            clean_res.pages.len(),
            1,
            "organize_pages {kind} must clean 1 page"
        );

        let bytes_cleaned = mgr.get_raw_bytes(&blank.doc_id).expect("raw cleaned");
        assert!(
            detect_scanned_pages(&bytes_cleaned).unwrap().is_empty(),
            "cleaned {kind} page should no longer be raw raster scan"
        );

        // Undo restores the original scanned page
        mgr.undo(&blank.doc_id)
            .unwrap_or_else(|e| panic!("undo organize {kind}: {e}"));
        let bytes_undone = mgr.get_raw_bytes(&blank.doc_id).expect("raw undone");
        assert_eq!(
            detect_scanned_pages(&bytes_undone).unwrap().len(),
            1,
            "undo organize {kind} must restore scanned page"
        );
        mgr.close_doc(&blank.doc_id);

        // Path B: merge_files_to_pdf
        let merged_path = dir.join(format!("merged_{kind}.pdf"));
        mgr.merge_files_to_pdf(
            &[MergeInput::Image {
                path: path.clone(),
                width_pt: 595.28,
                height_pt: 841.89,
            }],
            None,
            &merged_path.to_string_lossy(),
        )
        .unwrap_or_else(|e| panic!("merge_files_to_pdf {kind}: {e}"));
        let merged = mgr
            .open_pdf(&merged_path.to_string_lossy(), None)
            .unwrap_or_else(|e| panic!("open merged {kind}: {e}"));
        let merged_bytes = mgr.get_raw_bytes(&merged.doc_id).expect("merged bytes");
        let merged_detected = detect_scanned_pages(&merged_bytes)
            .unwrap_or_else(|e| panic!("detect_scanned_pages merge {kind}: {e}"));
        assert_eq!(
            merged_detected.len(),
            1,
            "merge_files {kind} 3000x4000 page must be detected as scan"
        );
        assert_eq!(
            (merged_detected[0].width_px, merged_detected[0].height_px),
            (3000, 4000)
        );
        let merged_clean = mgr
            .clean_scanned_pages(
                &merged.doc_id,
                &ScanCleanOptions::default(),
                &std::sync::atomic::AtomicBool::new(false),
                |_| {},
            )
            .unwrap_or_else(|e| panic!("clean_scanned_pages merge {kind}: {e}"));
        assert_eq!(merged_clean.pages.len(), 1);
        mgr.undo(&merged.doc_id)
            .unwrap_or_else(|e| panic!("undo merge {kind}: {e}"));
        let merged_undone = mgr.get_raw_bytes(&merged.doc_id).expect("merged undone");
        assert_eq!(detect_scanned_pages(&merged_undone).unwrap().len(), 1);
        mgr.close_doc(&merged.doc_id);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn stream_filter_name(s: &LopdfStream) -> Option<Vec<u8>> {
    match s.dict.get(b"Filter").ok()? {
        LopdfObject::Name(n) => Some(n.clone()),
        LopdfObject::Array(a) if a.len() == 1 => a[0].as_name().ok().map(|b| b.to_vec()),
        _ => None,
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn make_jpeg_segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let seg_len = (payload.len() + 2) as u16;
    let mut seg = Vec::with_capacity(2 + seg_len as usize);
    seg.extend_from_slice(&[0xFF, marker]);
    seg.extend_from_slice(&seg_len.to_be_bytes());
    seg.extend_from_slice(payload);
    seg
}

/// Build a textured 640x480 RGB image whose JPEG encoding is large enough (~50-100 KB)
/// that PDF container overhead is well below 5%.
fn make_textured_rgb_640x480() -> RgbImage {
    ImageBuffer::from_fn(640, 480, |x, y| {
        let mut h = (x.wrapping_mul(374_761_393))
            .wrapping_add(y.wrapping_mul(668_265_263))
            .wrapping_add((x ^ y).wrapping_mul(2_246_822_519));
        h ^= h >> 13;
        h = h.wrapping_mul(1_274_126_177);
        h ^= h >> 16;
        let r = (((x * 255) / 640) as u8).saturating_add((h & 0x3F) as u8);
        let g = (((y * 255) / 480) as u8).saturating_add(((h >> 8) & 0x3F) as u8);
        let b = ((((x + y) * 127) / 640) as u8).saturating_add(((h >> 16) & 0x3F) as u8);
        Rgb([r, g, b])
    })
}

/// Build a minimal valid RFC 6386 VP8 lossy WebP (16x16 solid mid-gray, opaque).
fn make_minimal_lossy_webp_16x16() -> Vec<u8> {
    let part0 = [0u8; 32];
    let part1 = [0u8; 16];
    let tag: u32 = ((part0.len() as u32) << 5) | (1 << 4); // keyframe, version 0, show_frame = 1
    let mut vp8 = Vec::with_capacity(10 + part0.len() + part1.len());
    vp8.push((tag & 0xFF) as u8);
    vp8.push(((tag >> 8) & 0xFF) as u8);
    vp8.push(((tag >> 16) & 0xFF) as u8);
    vp8.extend_from_slice(&[0x9d, 0x01, 0x2a]);
    vp8.extend_from_slice(&16u16.to_le_bytes());
    vp8.extend_from_slice(&16u16.to_le_bytes());
    vp8.extend_from_slice(&part0);
    vp8.extend_from_slice(&part1);

    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    body.extend_from_slice(b"VP8 ");
    body.extend_from_slice(&(vp8.len() as u32).to_le_bytes());
    body.extend_from_slice(&vp8);
    if vp8.len() % 2 == 1 {
        body.push(0);
    }

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Build a transparent lossy WebP (VP8X + uncompressed ALPH + VP8 ) of size 16x16.
fn make_transparent_lossy_webp_16x16() -> Vec<u8> {
    let opaque_webp = make_minimal_lossy_webp_16x16();
    let vp8_chunk = &opaque_webp[12..];

    let mut vp8x = [0u8; 10];
    vp8x[0] = 0x10; // Alpha flag
    vp8x[4] = 15; // width - 1 = 15
    vp8x[7] = 15; // height - 1 = 15

    // Uncompressed ALPH chunk: 1 header byte (0x00: no preproc, no filter, raw) + 16*16 alpha bytes
    let mut alph = Vec::with_capacity(1 + 256);
    alph.push(0x00);
    for _y in 0..16 {
        for x in 0..16 {
            alph.push(if x < 8 { 0 } else { 255 });
        }
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    body.extend_from_slice(b"VP8X");
    body.extend_from_slice(&10u32.to_le_bytes());
    body.extend_from_slice(&vp8x);
    body.extend_from_slice(b"ALPH");
    body.extend_from_slice(&(alph.len() as u32).to_le_bytes());
    body.extend_from_slice(&alph);
    if alph.len() % 2 == 1 {
        body.push(0);
    }
    body.extend_from_slice(vp8_chunk);

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[test]
fn test_jpeg_orientation_1_passthrough_exact_pixels_and_size_under_5_percent() {
    let dir = std::env::temp_dir().join(format!("rustpdf_jpg_pass_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    let img = make_textured_rgb_640x480();
    let base_jpg = encode_baseline_jpeg(&img, 90);
    let orient1_jpg = inject_after_soi(&base_jpg, &build_exif_app1(1, false));
    let expected_pixels = image::load_from_memory_with_format(&orient1_jpg, image::ImageFormat::Jpeg)
        .expect("decode source jpeg")
        .to_rgb8()
        .into_raw();

    let jpg_path = dir.join("orient1.jpg");
    std::fs::write(&jpg_path, &orient1_jpg).unwrap();

    // 1. append_image_page via organize_pages
    let blank = mgr.create_blank_pdf(595.28, 841.89).expect("blank");
    mgr.organize_pages(
        &blank.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: jpg_path.to_string_lossy().to_string(),
            width_pt: 595.28,
            height_pt: 841.89,
            rotate_delta: 0,
        }],
    )
    .expect("organize jpeg");
    let pdf_bytes = mgr.get_raw_bytes(&blank.doc_id).expect("raw bytes");

    let max_allowed = (orient1_jpg.len() * 105) / 100;
    assert!(
        pdf_bytes.len() <= max_allowed,
        "PDF size {} exceeds 105% of JPEG size {} (max {})",
        pdf_bytes.len(),
        orient1_jpg.len(),
        max_allowed
    );

    let imgs = page_image_streams(&pdf_bytes, 0);
    assert_eq!(imgs.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs[0].1).as_deref(),
        Some(b"DCTDecode".as_slice()),
        "Orientation-1 JPEG must embed directly as /DCTDecode"
    );
    assert!(!imgs[0].1.dict.has(b"SMask"));
    let embedded_pixels =
        image::load_from_memory_with_format(&imgs[0].1.content, image::ImageFormat::Jpeg)
            .expect("decode embedded DCTDecode stream")
            .to_rgb8()
            .into_raw();
    assert_eq!(
        embedded_pixels, expected_pixels,
        "embedded JPEG stream must decode bit-for-bit identically to original JPEG"
    );
    mgr.close_doc(&blank.doc_id);

    // 2. insert_image_object also embeds as /DCTDecode with bit-exact pixels
    let d2 = mgr.create_blank_pdf(595.28, 841.89).expect("blank 2");
    mgr.insert_image_object(
        &d2.doc_id,
        0,
        &jpg_path.to_string_lossy(),
        NormRect {
            x: 0.05,
            y: 0.05,
            w: 0.9,
            h: 0.9,
        },
    )
    .expect("insert jpeg");
    let pdf2 = mgr.get_raw_bytes(&d2.doc_id).expect("raw bytes 2");
    let imgs2 = page_image_streams(&pdf2, 0);
    assert_eq!(imgs2.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs2[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );
    assert!(!imgs2[0].1.dict.has(b"SMask"));
    let embedded2 =
        image::load_from_memory_with_format(&imgs2[0].1.content, image::ImageFormat::Jpeg)
            .expect("decode inserted DCTDecode")
            .to_rgb8()
            .into_raw();
    assert_eq!(embedded2, expected_pixels);
    mgr.close_doc(&d2.doc_id);

    let _ = std::fs::remove_dir_all(&dir);
}

fn strip_leading_app0(jpeg: &[u8]) -> Vec<u8> {
    assert!(jpeg.starts_with(&[0xFF, 0xD8]));
    if jpeg.len() >= 6 && jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        let len = u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
        let end = 4 + len;
        if end <= jpeg.len() {
            let mut out = Vec::with_capacity(jpeg.len() - (end - 2));
            out.extend_from_slice(&[0xFF, 0xD8]);
            out.extend_from_slice(&jpeg[end..]);
            return out;
        }
    }
    jpeg.to_vec()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[test]
fn test_jpeg_privacy_metadata_and_post_eoi_stripped_while_keeping_app0_app2_app14() {
    let dir = std::env::temp_dir().join(format!("rustpdf_jpg_priv_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    let upright = make_quadrant_rgb(64, 40);
    let base_jpg = strip_leading_app0(&encode_baseline_jpeg(&upright, 92));

    // APP0 JFIF with a 4x2 uncompressed RGB thumbnail (24 secret bytes) -> header kept (14 bytes, xt=0, yt=0), thumbnail stripped!
    let mut jfif_with_thumb = Vec::new();
    jfif_with_thumb.extend_from_slice(b"JFIF\0");
    jfif_with_thumb.extend_from_slice(&[0x01, 0x02]); // version 1.2
    jfif_with_thumb.push(0x01); // units: dpi
    jfif_with_thumb.extend_from_slice(&300u16.to_be_bytes()); // Xdensity = 300
    jfif_with_thumb.extend_from_slice(&300u16.to_be_bytes()); // Ydensity = 300
    jfif_with_thumb.push(4); // Xthumbnail = 4
    jfif_with_thumb.push(2); // Ythumbnail = 2
    jfif_with_thumb.extend_from_slice(b"SECRET_JFIF_THUMB_24BYTE"); // 4 * 2 * 3 = 24 bytes
    let app0_jfif_thumb = make_jpeg_segment(0xE0, &jfif_with_thumb);

    // APP0 JFXX thumbnail extension (must be STRIPPED!)
    let app0_jfxx = make_jpeg_segment(
        0xE0,
        b"JFXX\0\x10\xFF\xD8SECRET_JFXX_THUMB_PAYLOAD\xFF\xD9",
    );

    // Unknown APP0 (must be STRIPPED!)
    let app0_other = make_jpeg_segment(0xE0, b"OTHER0SECRET_OTHER_APP0");

    // Build APP1 EXIF with Orientation=1, GPS secret string, AND an embedded JPEG thumbnail (FF D8 ... FF D9)
    let mut exif_payload = b"Exif\0\0".to_vec();
    exif_payload.extend_from_slice(&build_exif_tiff_payload(1, false));
    exif_payload.extend_from_slice(b"SECRET_GPS_LAT_21_0285_LON_105_8542");
    exif_payload.extend_from_slice(&[0xFF, 0xD8]);
    exif_payload.extend_from_slice(b"SECRET_EMBEDDED_THUMBNAIL_BYTES");
    exif_payload.extend_from_slice(&[0xFF, 0xD9]);
    let app1_exif = make_jpeg_segment(0xE1, &exif_payload);

    // APP1 XMP
    let mut xmp_payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    xmp_payload.extend_from_slice(b"<x:xmpmeta>SECRET_XMP_DEVICE_OWNER</x:xmpmeta>");
    let app1_xmp = make_jpeg_segment(0xE1, &xmp_payload);

    // Multi-chunk APP2 ICC_PROFILE (must ALL be KEPT in exact order!)
    let icc1_payload = b"ICC_PROFILE\0\x01\x03KEEP_ICC_CHUNK_ONE";
    let icc2_payload = b"ICC_PROFILE\0\x02\x03KEEP_ICC_CHUNK_TWO";
    let icc3_payload = b"ICC_PROFILE\0\x03\x03KEEP_ICC_CHUNK_THREE";
    let app2_icc1 = make_jpeg_segment(0xE2, icc1_payload);
    let app2_icc2 = make_jpeg_segment(0xE2, icc2_payload);
    let app2_icc3 = make_jpeg_segment(0xE2, icc3_payload);

    // APP2 MPF, FPXR, and unknown APP2 (must ALL be STRIPPED!)
    let app2_mpf = make_jpeg_segment(0xE2, b"MPF\0SECRET_MPF_AUX_PREVIEW_IMAGE");
    let app2_fpxr = make_jpeg_segment(0xE2, b"FPXR\0SECRET_FPXR_STREAM_DATA");
    let app2_other = make_jpeg_segment(0xE2, b"OTHER2SECRET_OTHER_APP2");

    // APP13 Photoshop / IPTC (must be STRIPPED!)
    let app13_iptc = make_jpeg_segment(0xED, b"Photoshop 3.0\0SECRET_APP13_IPTC_RECORD");

    // APP14 Adobe YCbCr marker (must be KEPT!)
    let app14_adobe = make_jpeg_segment(0xEE, b"Adobe\x00\x64\x00\x00\x00\x00\x01");

    // COM comment (must be STRIPPED!)
    let com_seg = make_jpeg_segment(0xFE, b"SECRET_JPEG_COM_COMMENT");

    let mut extra_headers = Vec::new();
    extra_headers.extend_from_slice(&app0_jfif_thumb);
    extra_headers.extend_from_slice(&app0_jfxx);
    extra_headers.extend_from_slice(&app0_other);
    extra_headers.extend_from_slice(&app1_exif);
    extra_headers.extend_from_slice(&app1_xmp);
    extra_headers.extend_from_slice(&app2_icc1);
    extra_headers.extend_from_slice(&app2_mpf);
    extra_headers.extend_from_slice(&app2_icc2);
    extra_headers.extend_from_slice(&app2_fpxr);
    extra_headers.extend_from_slice(&app2_other);
    extra_headers.extend_from_slice(&app2_icc3);
    extra_headers.extend_from_slice(&app13_iptc);
    extra_headers.extend_from_slice(&app14_adobe);
    extra_headers.extend_from_slice(&com_seg);

    let mut dirty_jpg = inject_after_soi(&base_jpg, &extra_headers);
    // Append trailing motion-photo / depth-map data after EOI (must be STRIPPED!)
    dirty_jpg.extend_from_slice(b"SECRET_AFTER_EOI_MOTION_PHOTO_DEPTH_MAP");

    let orig_pixels = image::load_from_memory_with_format(&dirty_jpg, image::ImageFormat::Jpeg)
        .expect("decode original dirty jpeg")
        .to_rgb8()
        .into_raw();

    let jpg_path = dir.join("dirty.jpg");
    std::fs::write(&jpg_path, &dirty_jpg).unwrap();

    let blank = mgr.create_blank_pdf(320.0, 200.0).expect("blank");
    mgr.organize_pages(
        &blank.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: jpg_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed dirty jpeg");
    let pdf_bytes = mgr.get_raw_bytes(&blank.doc_id).expect("raw bytes");

    let forbidden: &[&[u8]] = &[
        b"SECRET_JFIF_THUMB_24BYTE",
        b"JFXX\0",
        b"SECRET_JFXX_THUMB_PAYLOAD",
        b"SECRET_OTHER_APP0",
        b"SECRET_GPS_LAT_21_0285_LON_105_8542",
        b"SECRET_EMBEDDED_THUMBNAIL_BYTES",
        b"SECRET_XMP_DEVICE_OWNER",
        b"MPF\0",
        b"SECRET_MPF_AUX_PREVIEW_IMAGE",
        b"FPXR\0",
        b"SECRET_FPXR_STREAM_DATA",
        b"SECRET_OTHER_APP2",
        b"SECRET_APP13_IPTC_RECORD",
        b"SECRET_JPEG_COM_COMMENT",
        b"SECRET_AFTER_EOI_MOTION_PHOTO_DEPTH_MAP",
    ];
    for secret in forbidden {
        assert!(
            !contains_subslice(&pdf_bytes, secret),
            "Saved PDF leaked private JPEG metadata: {}",
            String::from_utf8_lossy(secret)
        );
    }

    let imgs = page_image_streams(&pdf_bytes, 0);
    assert_eq!(imgs.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );
    let embedded = &imgs[0].1.content;

    // Sanitized JFIF APP0 must be kept with exact 14-byte header (length = 16) and zeroed thumbnail dims
    let mut expected_jfif = Vec::new();
    expected_jfif.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
    expected_jfif.extend_from_slice(b"JFIF\0");
    expected_jfif.extend_from_slice(&[0x01, 0x02, 0x01]);
    expected_jfif.extend_from_slice(&300u16.to_be_bytes());
    expected_jfif.extend_from_slice(&300u16.to_be_bytes());
    expected_jfif.extend_from_slice(&[0x00, 0x00]); // Xthumbnail=0, Ythumbnail=0
    assert!(
        contains_subslice(embedded, &expected_jfif),
        "Sanitized 14-byte JFIF APP0 with zeroed thumbnail counts must be preserved"
    );

    // All three ICC_PROFILE APP2 chunks must be preserved intact and in exact original order
    let p1 = find_subslice(embedded, icc1_payload).expect("ICC chunk 1 preserved");
    let p2 = find_subslice(embedded, icc2_payload).expect("ICC chunk 2 preserved");
    let p3 = find_subslice(embedded, icc3_payload).expect("ICC chunk 3 preserved");
    assert!(
        p1 < p2 && p2 < p3,
        "Multi-chunk ICC_PROFILE segments must keep their original order: {p1}, {p2}, {p3}"
    );

    assert!(
        contains_subslice(embedded, b"Adobe\x00\x64\x00\x00\x00\x00\x01"),
        "APP14 Adobe segment must be preserved"
    );
    assert!(
        embedded.ends_with(&[0xFF, 0xD9]),
        "Embedded JPEG stream must end cleanly at EOI"
    );

    // Embedded JPEG stream must still decode bit-for-bit identically to the source JPEG
    let embedded_pixels = image::load_from_memory_with_format(embedded, image::ImageFormat::Jpeg)
        .expect("decode embedded DCTDecode")
        .to_rgb8()
        .into_raw();
    assert_eq!(
        embedded_pixels, orig_pixels,
        "Stripped JPEG must decode identically to source JPEG"
    );

    // Short / malformed JFIF APP0 must drop only that segment without rejecting the whole JPEG
    let short_jfif = make_jpeg_segment(0xE0, b"JFIF\0\x01\x01");
    let bad_thumb_jfif = make_jpeg_segment(
        0xE0,
        b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x10\x10SHORT", // declares 16x16 thumb but only 5 bytes follow
    );
    let mut malformed_app0_hdrs = Vec::new();
    malformed_app0_hdrs.extend_from_slice(&short_jfif);
    malformed_app0_hdrs.extend_from_slice(&bad_thumb_jfif);
    let short_jfif_jpg = inject_after_soi(&base_jpg, &malformed_app0_hdrs);
    let short_path = dir.join("short_jfif.jpg");
    std::fs::write(&short_path, &short_jfif_jpg).unwrap();

    let d_short = mgr.create_blank_pdf(320.0, 200.0).expect("blank short jfif");
    mgr.organize_pages(
        &d_short.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: short_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed short-jfif jpeg");
    let pdf_short = mgr.get_raw_bytes(&d_short.doc_id).expect("raw short");
    let imgs_short = page_image_streams(&pdf_short, 0);
    assert_eq!(imgs_short.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs_short[0].1).as_deref(),
        Some(b"DCTDecode".as_slice()),
        "Short/corrupt JFIF APP0 must drop only the segment and still passthrough /DCTDecode"
    );
    assert!(!contains_subslice(&imgs_short[0].1.content, b"JFIF\0"));
    assert!(!contains_subslice(&pdf_short, b"SHORT"));
    let short_pixels =
        image::load_from_memory_with_format(&imgs_short[0].1.content, image::ImageFormat::Jpeg)
            .expect("decode short-jfif embedded stream")
            .to_rgb8()
            .into_raw();
    assert_eq!(short_pixels, orig_pixels);
    mgr.close_doc(&d_short.doc_id);

    // Also verify rotated JPEG (Orientation=6) with private metadata re-encodes to /DCTDecode without leaking secrets
    let mut dirty_o6 = inject_after_soi(&make_oriented_jpeg(6, false), &com_seg);
    dirty_o6.extend_from_slice(b"SECRET_AFTER_EOI_MOTION_PHOTO_DEPTH_MAP");
    let o6_path = dir.join("dirty_o6.jpg");
    std::fs::write(&o6_path, &dirty_o6).unwrap();

    let d6 = mgr.create_blank_pdf(320.0, 200.0).expect("blank o6");
    mgr.organize_pages(
        &d6.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: o6_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed rotated jpeg");
    let pdf6 = mgr.get_raw_bytes(&d6.doc_id).expect("raw o6");
    assert!(!contains_subslice(&pdf6, b"SECRET_JPEG_COM_COMMENT"));
    assert!(!contains_subslice(
        &pdf6,
        b"SECRET_AFTER_EOI_MOTION_PHOTO_DEPTH_MAP"
    ));
    let imgs6 = page_image_streams(&pdf6, 0);
    assert_eq!(imgs6.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs6[0].1).as_deref(),
        Some(b"DCTDecode".as_slice()),
        "Orientation != 1 JPEG must re-encode as /DCTDecode (q=92)"
    );
    assert!(!imgs6[0].1.dict.has(b"SMask"));
    let rendered6 = render_first_page_rgba(&pdf6);
    let (rw, rh) = rendered6.dimensions();
    assert_red(rendered6.get_pixel(rw / 3, rh / 3).0, "o6 pdf TL");
    assert_green(rendered6.get_pixel((rw * 2) / 3, rh / 3).0, "o6 pdf TR");
    assert_blue(rendered6.get_pixel(rw / 3, (rh * 2) / 3).0, "o6 pdf BL");
    assert_yellow(
        rendered6.get_pixel((rw * 2) / 3, (rh * 2) / 3).0,
        "o6 pdf BR",
    );

    mgr.close_doc(&blank.doc_id);
    mgr.close_doc(&d6.doc_id);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_jpeg_grayscale_progressive_and_cmyk_render_correct_colors() {
    let dir = std::env::temp_dir().join(format!("rustpdf_jpg_vars_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    // 1. Grayscale 8-bit JPEG (4 distinct gray quadrants: 30, 100, 170, 235)
    let gray_img: Vec<u8> = (0..40u32)
        .flat_map(|y| {
            (0..64u32).map(move |x| match (x >= 32, y >= 20) {
                (false, false) => 30u8,
                (true, false) => 100u8,
                (false, true) => 170u8,
                (true, true) => 235u8,
            })
        })
        .collect();
    let gray_jpg = encode_jpeg_moz(&gray_img, 64, 40, 95, true).expect("encode gray jpeg");
    let gray_path = dir.join("gray.jpg");
    std::fs::write(&gray_path, &gray_jpg).unwrap();

    let d_gray = mgr.create_blank_pdf(320.0, 200.0).expect("blank gray");
    mgr.organize_pages(
        &d_gray.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: gray_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed gray jpeg");
    let pdf_gray = mgr.get_raw_bytes(&d_gray.doc_id).expect("gray bytes");
    let imgs_gray = page_image_streams(&pdf_gray, 0);
    assert_eq!(imgs_gray.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs_gray[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );
    assert_eq!(
        imgs_gray[0]
            .1
            .dict
            .get(b"ColorSpace")
            .and_then(|o| o.as_name())
            .ok(),
        Some(b"DeviceGray".as_slice())
    );
    let r_gray = render_first_page_rgba(&pdf_gray);
    let (gw, gh) = r_gray.dimensions();
    let check_gray = |px: [u8; 4], want: i32, lbl: &str| {
        assert!(
            (px[0] as i32 - want).abs() <= 15
                && (px[1] as i32 - want).abs() <= 15
                && (px[2] as i32 - want).abs() <= 15,
            "{lbl}: expected gray ~{want}, got {:?}",
            px
        );
    };
    check_gray(r_gray.get_pixel(gw / 3, gh / 3).0, 30, "gray TL");
    check_gray(r_gray.get_pixel((gw * 2) / 3, gh / 3).0, 100, "gray TR");
    check_gray(r_gray.get_pixel(gw / 3, (gh * 2) / 3).0, 170, "gray BL");
    check_gray(
        r_gray.get_pixel((gw * 2) / 3, (gh * 2) / 3).0,
        235,
        "gray BR",
    );
    mgr.close_doc(&d_gray.doc_id);

    // 2. Progressive JPEG (SOF2 = 0xFF 0xC2)
    let quad = make_quadrant_rgb(64, 40);
    let prog_jpg = MozEncoder::new(MozPreset::ProgressiveSmallest)
        .progressive(true)
        .quality(92)
        .encode_rgb(quad.as_raw(), 64, 40)
        .expect("encode progressive jpeg");
    assert!(
        contains_subslice(&prog_jpg, &[0xFF, 0xC2]),
        "mozjpeg progressive output must contain SOF2 marker"
    );
    let prog_path = dir.join("prog.jpg");
    std::fs::write(&prog_path, &prog_jpg).unwrap();

    let d_prog = mgr.create_blank_pdf(320.0, 200.0).expect("blank prog");
    mgr.organize_pages(
        &d_prog.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: prog_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed progressive jpeg");
    let pdf_prog = mgr.get_raw_bytes(&d_prog.doc_id).expect("prog bytes");
    let imgs_prog = page_image_streams(&pdf_prog, 0);
    assert_eq!(imgs_prog.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs_prog[0].1).as_deref(),
        Some(b"DCTDecode".as_slice()),
        "progressive JPEG must embed directly via /DCTDecode"
    );
    let r_prog = render_first_page_rgba(&pdf_prog);
    let (pw, ph) = r_prog.dimensions();
    assert_red(r_prog.get_pixel(pw / 3, ph / 3).0, "prog TL");
    assert_green(r_prog.get_pixel((pw * 2) / 3, ph / 3).0, "prog TR");
    assert_blue(r_prog.get_pixel(pw / 3, (ph * 2) / 3).0, "prog BL");
    assert_yellow(r_prog.get_pixel((pw * 2) / 3, (ph * 2) / 3).0, "prog BR");
    mgr.close_doc(&d_prog.doc_id);

    // 3. CMYK JPEG (4 components, Adobe APP14 transform=0) -> must go through decoded path (DeviceRGB, no SMask) and match decoded colors
    let cmyk_blocks: Vec<[u8; 4]> = (0..5usize)
        .flat_map(|by| {
            (0..8usize).map(move |bx| {
                // Adobe CMYK stores inverted inks (255 = 0% ink, 0 = 100% ink)
                match (bx >= 4, by >= 2) {
                    (false, false) => [255, 25, 25, 255],  // Red (C=0, M=90%, Y=90%, K=0)
                    (true, false) => [25, 255, 25, 255],   // Green (C=90%, M=0, Y=90%, K=0)
                    (false, true) => [25, 45, 255, 255],   // Blue (C=90%, M=82%, Y=0, K=0)
                    (true, true) => [255, 255, 25, 255],   // Yellow (C=0, M=0, Y=90%, K=0)
                }
            })
        })
        .collect();
    let cmyk_jpg = encode_flat_block_jpeg_4ch(64, 40, &cmyk_blocks, Some(0));
    let cmyk_expected = decode_image_to_rgba(&cmyk_jpg).expect("decode cmyk reference");
    assert_red(cmyk_expected.get_pixel(16, 8).0, "cmyk ref TL");
    assert_green(cmyk_expected.get_pixel(48, 8).0, "cmyk ref TR");
    assert_blue(cmyk_expected.get_pixel(16, 32).0, "cmyk ref BL");
    assert_yellow(cmyk_expected.get_pixel(48, 32).0, "cmyk ref BR");

    let cmyk_path = dir.join("cmyk.jpg");
    std::fs::write(&cmyk_path, &cmyk_jpg).unwrap();

    let d_cmyk = mgr.create_blank_pdf(320.0, 200.0).expect("blank cmyk");
    mgr.organize_pages(
        &d_cmyk.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: cmyk_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed cmyk jpeg");
    let pdf_cmyk = mgr.get_raw_bytes(&d_cmyk.doc_id).expect("cmyk bytes");
    let imgs_cmyk = page_image_streams(&pdf_cmyk, 0);
    assert_eq!(imgs_cmyk.len(), 1);
    assert!(
        !imgs_cmyk[0].1.dict.has(b"SMask"),
        "opaque CMYK JPEG must not emit /SMask"
    );
    assert_eq!(
        imgs_cmyk[0]
            .1
            .dict
            .get(b"ColorSpace")
            .and_then(|o| o.as_name())
            .ok(),
        Some(b"DeviceRGB".as_slice()),
        "CMYK JPEG must use decoded RGB path instead of raw DeviceCMYK DCTDecode"
    );
    let r_cmyk = render_first_page_rgba(&pdf_cmyk);
    let (cw, ch) = r_cmyk.dimensions();
    let samples = [
        ((cw / 3, ch / 4), (16, 8), "cmyk TL"),
        (((cw * 2) / 3, ch / 4), (48, 8), "cmyk TR"),
        ((cw / 3, (ch * 3) / 4), (16, 32), "cmyk BL"),
        (((cw * 2) / 3, (ch * 3) / 4), (48, 32), "cmyk BR"),
    ];
    for ((rx, ry), (ex, ey), lbl) in samples {
        let got = r_cmyk.get_pixel(rx, ry).0;
        let want = cmyk_expected.get_pixel(ex, ey).0;
        for ch_i in 0..3 {
            assert!(
                (got[ch_i] as i32 - want[ch_i] as i32).abs() <= 10,
                "{lbl} ch {ch_i}: rendered {:?} differs from decoded reference {:?}",
                got,
                want
            );
        }
    }
    mgr.close_doc(&d_cmyk.doc_id);

    // 4. 3-channel RGB JPEG (APP14 transform=0, not YCbCr) -> renders exact colors via /DCTDecode
    let rgb_blocks: Vec<[u8; 3]> = (0..5usize)
        .flat_map(|by| {
            (0..8usize).map(move |bx| match (bx >= 4, by >= 2) {
                (false, false) => [230, 30, 30],  // Red
                (true, false) => [30, 210, 40],   // Green
                (false, true) => [30, 60, 230],   // Blue
                (true, true) => [235, 220, 30],   // Yellow
            })
        })
        .collect();
    let rgb_jpg = encode_flat_block_jpeg_3ch_rgb(64, 40, &rgb_blocks);
    let rgb_path = dir.join("rgb_app14.jpg");
    std::fs::write(&rgb_path, &rgb_jpg).unwrap();

    let d_rgb = mgr.create_blank_pdf(320.0, 200.0).expect("blank rgb jpg");
    mgr.organize_pages(
        &d_rgb.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: rgb_path.to_string_lossy().to_string(),
            width_pt: 320.0,
            height_pt: 200.0,
            rotate_delta: 0,
        }],
    )
    .expect("embed rgb app14 jpeg");
    let pdf_rgb = mgr.get_raw_bytes(&d_rgb.doc_id).expect("rgb bytes");
    let imgs_rgb = page_image_streams(&pdf_rgb, 0);
    assert_eq!(imgs_rgb.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs_rgb[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );
    let r_rgb = render_first_page_rgba(&pdf_rgb);
    let (rw, rh) = r_rgb.dimensions();
    assert_red(r_rgb.get_pixel(rw / 3, rh / 4).0, "rgb_app14 TL");
    assert_green(r_rgb.get_pixel((rw * 2) / 3, rh / 4).0, "rgb_app14 TR");
    assert_blue(r_rgb.get_pixel(rw / 3, (rh * 3) / 4).0, "rgb_app14 BL");
    assert_yellow(
        r_rgb.get_pixel((rw * 2) / 3, (rh * 3) / 4).0,
        "rgb_app14 BR",
    );
    mgr.close_doc(&d_rgb.doc_id);

    let _ = std::fs::remove_dir_all(&dir);
}

struct JpegBitWriter {
    bytes: Vec<u8>,
    acc: u32,
    nbits: u8,
}

impl JpegBitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            acc: 0,
            nbits: 0,
        }
    }

    fn write_bits(&mut self, val: u32, len: u8) {
        for shift in (0..len).rev() {
            self.acc = (self.acc << 1) | ((val >> shift) & 1);
            self.nbits += 1;
            if self.nbits == 8 {
                let b = (self.acc & 0xFF) as u8;
                self.bytes.push(b);
                if b == 0xFF {
                    self.bytes.push(0x00);
                }
                self.acc = 0;
                self.nbits = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            let pad = 8 - self.nbits;
            self.write_bits((1u32 << pad) - 1, pad);
        }
        self.bytes
    }
}

/// Standard Annex K DC luminance Huffman codes for categories 0..=11: (code, bit_len).
const STD_DC_HUFF: [(u32, u8); 12] = [
    (0b00, 2),          // 0
    (0b010, 3),         // 1
    (0b011, 3),         // 2
    (0b100, 3),         // 3
    (0b101, 3),         // 4
    (0b110, 3),         // 5
    (0b1110, 4),        // 6
    (0b11110, 5),       // 7
    (0b111110, 6),      // 8
    (0b1111110, 7),     // 9
    (0b11111110, 8),    // 10
    (0b111111110, 9),   // 11
];

fn encode_dc_diff(bw: &mut JpegBitWriter, diff: i32) {
    if diff == 0 {
        let (code, len) = STD_DC_HUFF[0];
        bw.write_bits(code, len);
        return;
    }
    let abs_d = diff.unsigned_abs();
    let cat = (32 - abs_d.leading_zeros()) as usize;
    let (code, len) = STD_DC_HUFF[cat];
    bw.write_bits(code, len);
    let mag = if diff > 0 {
        diff as u32
    } else {
        ((1i32 << cat) - 1 + diff) as u32
    };
    bw.write_bits(mag, cat as u8);
}

/// Encode a baseline 8-bit 4:4:4 JPEG with `ncomp` components where each 8x8 block has a solid value.
fn encode_flat_block_jpeg_nch(
    width: u16,
    height: u16,
    ncomp: u8,
    blocks: &[Vec<u8>],
    adobe_transform: Option<u8>,
) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    if let Some(tr) = adobe_transform {
        let payload = [
            b'A', b'd', b'o', b'b', b'e', 0x00, 0x64, 0x00, 0x00, 0x00, 0x00, tr,
        ];
        out.extend_from_slice(&make_jpeg_segment(0xEE, &payload));
    }
    // DQT table 0: all 1s (unit quantization)
    let mut dqt = vec![0x00u8];
    dqt.extend_from_slice(&[1u8; 64]);
    out.extend_from_slice(&make_jpeg_segment(0xDB, &dqt));

    // SOF0
    let mut sof = Vec::new();
    sof.push(8);
    sof.extend_from_slice(&height.to_be_bytes());
    sof.extend_from_slice(&width.to_be_bytes());
    sof.push(ncomp);
    for c in 1..=ncomp {
        sof.push(c);
        sof.push(0x11);
        sof.push(0x00);
    }
    out.extend_from_slice(&make_jpeg_segment(0xC0, &sof));

    // DHT DC table 0 (standard Annex K luminance DC)
    let mut dht_dc = vec![0x00u8];
    dht_dc.extend_from_slice(&[0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    dht_dc.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    out.extend_from_slice(&make_jpeg_segment(0xC4, &dht_dc));

    // DHT AC table 0 (single EOB symbol 0x00 -> 1-bit code 0)
    let mut dht_ac = vec![0x10u8];
    dht_ac.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    dht_ac.push(0x00);
    out.extend_from_slice(&make_jpeg_segment(0xC4, &dht_ac));

    // SOS
    let mut sos = vec![ncomp];
    for c in 1..=ncomp {
        sos.push(c);
        sos.push(0x00);
    }
    sos.extend_from_slice(&[0, 63, 0]);
    out.extend_from_slice(&make_jpeg_segment(0xDA, &sos));

    let mut bw = JpegBitWriter::new();
    let mut prev_dc = vec![0i32; ncomp as usize];
    for blk in blocks {
        for c in 0..(ncomp as usize) {
            let dc = 8 * (blk[c] as i32 - 128);
            encode_dc_diff(&mut bw, dc - prev_dc[c]);
            prev_dc[c] = dc;
            bw.write_bits(0, 1); // AC EOB
        }
    }
    out.extend_from_slice(&bw.finish());
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn encode_flat_block_jpeg_4ch(
    width: u16,
    height: u16,
    blocks: &[[u8; 4]],
    adobe_transform: Option<u8>,
) -> Vec<u8> {
    let v: Vec<Vec<u8>> = blocks.iter().map(|b| b.to_vec()).collect();
    encode_flat_block_jpeg_nch(width, height, 4, &v, adobe_transform)
}

fn encode_flat_block_jpeg_3ch_rgb(width: u16, height: u16, blocks: &[[u8; 3]]) -> Vec<u8> {
    let v: Vec<Vec<u8>> = blocks.iter().map(|b| b.to_vec()).collect();
    encode_flat_block_jpeg_nch(width, height, 3, &v, Some(0))
}

#[test]
fn test_container_lossy_classifiers_and_truncated_jpeg_fallback() {
    // HEIC / AVIF ISO BMFF ftyp detection
    let heic_hdr = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic";
    let avif_hdr = b"\x00\x00\x00\x18ftypavif\x00\x00\x00\x00avifmif1";
    let mif1_hdr = b"\x00\x00\x00\x14ftypmif1\x00\x00\x00\x00heic";
    let jxl_hdr = b"\x00\x00\x00\x14ftypjxl \x00\x00\x00\x00jxl ";
    assert!(crate::image_decode::is_heif_or_avif_container(heic_hdr));
    assert!(crate::image_decode::is_heif_or_avif_container(avif_hdr));
    assert!(crate::image_decode::is_heif_or_avif_container(mif1_hdr));
    assert!(!crate::image_decode::is_heif_or_avif_container(jxl_hdr));
    assert!(!crate::image_decode::is_heif_or_avif_container(b"\x89PNG\r\n\x1a\n"));

    // WebP lossy vs lossless detection
    assert!(crate::image_decode::is_webp_lossy(
        &make_minimal_lossy_webp_16x16()
    ));
    assert!(crate::image_decode::is_webp_lossy(
        &make_transparent_lossy_webp_16x16()
    ));
    assert!(!crate::image_decode::is_webp_lossy(&make_oriented_webp_exif(1)));

    // Truncated JPEG (missing EOI) must fall back cleanly instead of passing corrupt bytes raw
    let quad = make_quadrant_rgb(64, 40);
    let mut trunc_jpg = encode_baseline_jpeg(&quad, 92);
    assert!(trunc_jpg.ends_with(&[0xFF, 0xD9]));
    trunc_jpg.truncate(trunc_jpg.len() - 2); // strip EOI
    let prepared = crate::image_decode::prepare_image_for_pdf(&trunc_jpg);
    if let Ok(p) = prepared {
        assert_eq!((p.width, p.height), (64, 40));
    }
}

#[test]
fn test_webp_lossy_vs_lossless_embedding_policy() {
    let dir = std::env::temp_dir().join(format!("rustpdf_webp_pol_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    // 1. Opaque lossy WebP (VP8 ) -> re-encoded as JPEG q=92 (/DCTDecode, no /SMask)
    let lossy_webp = make_minimal_lossy_webp_16x16();
    let dec_lossy = decode_image_to_rgba(&lossy_webp).expect("decode synthetic VP8 lossy WebP");
    assert_eq!(dec_lossy.dimensions(), (16, 16));
    let lossy_path = dir.join("lossy.webp");
    std::fs::write(&lossy_path, &lossy_webp).unwrap();

    let d1 = mgr.create_blank_pdf(200.0, 200.0).expect("blank lossy");
    mgr.insert_image_object(
        &d1.doc_id,
        0,
        &lossy_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        },
    )
    .expect("insert lossy webp");
    let pdf1 = mgr.get_raw_bytes(&d1.doc_id).expect("bytes 1");
    let imgs1 = page_image_streams(&pdf1, 0);
    assert_eq!(imgs1.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs1[0].1).as_deref(),
        Some(b"DCTDecode".as_slice()),
        "opaque lossy WebP must re-encode as /DCTDecode"
    );
    assert!(!imgs1[0].1.dict.has(b"SMask"));
    mgr.close_doc(&d1.doc_id);

    // 2. Transparent lossy WebP (VP8X + ALPH + VP8 ) -> keeps /SMask (not JPEG)
    let trans_lossy = make_transparent_lossy_webp_16x16();
    let dec_trans = decode_image_to_rgba(&trans_lossy).expect("decode transparent lossy WebP");
    assert_eq!(dec_trans.dimensions(), (16, 16));
    assert_eq!(dec_trans.get_pixel(2, 8).0[3], 0);
    assert_eq!(dec_trans.get_pixel(12, 8).0[3], 255);
    let trans_lossy_path = dir.join("trans_lossy.webp");
    std::fs::write(&trans_lossy_path, &trans_lossy).unwrap();

    let d2 = mgr.create_blank_pdf(200.0, 200.0).expect("blank trans lossy");
    mgr.insert_image_object(
        &d2.doc_id,
        0,
        &trans_lossy_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        },
    )
    .expect("insert trans lossy webp");
    let pdf2 = mgr.get_raw_bytes(&d2.doc_id).expect("bytes 2");
    let imgs2 = page_image_streams(&pdf2, 0);
    assert_eq!(imgs2.len(), 1);
    assert!(
        imgs2[0].1.dict.has(b"SMask"),
        "transparent lossy WebP must keep /SMask"
    );
    mgr.close_doc(&d2.doc_id);

    // 3. Opaque lossless WebP (VP8L) -> keeps lossless FlateDecode, bit-exact pixels, no /SMask
    let lossless_rgb = ImageBuffer::from_fn(24, 16, |x, y| {
        Rgb([
            ((x * 11 + 5) % 256) as u8,
            ((y * 13 + 29) % 256) as u8,
            (((x + y) * 7 + 61) % 256) as u8,
        ])
    });
    let mut lossless_webp = Vec::new();
    image::DynamicImage::ImageRgb8(lossless_rgb.clone())
        .write_to(&mut Cursor::new(&mut lossless_webp), image::ImageFormat::WebP)
        .expect("encode lossless webp");
    let lossless_path = dir.join("lossless.webp");
    std::fs::write(&lossless_path, &lossless_webp).unwrap();

    let d3 = mgr.create_blank_pdf(200.0, 200.0).expect("blank lossless");
    mgr.insert_image_object(
        &d3.doc_id,
        0,
        &lossless_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        },
    )
    .expect("insert lossless webp");
    let pdf3 = mgr.get_raw_bytes(&d3.doc_id).expect("bytes 3");
    let imgs3 = page_image_streams(&pdf3, 0);
    assert_eq!(imgs3.len(), 1);
    assert_ne!(
        stream_filter_name(&imgs3[0].1).as_deref(),
        Some(b"DCTDecode".as_slice()),
        "lossless WebP must not be re-encoded as lossy JPEG"
    );
    assert!(!imgs3[0].1.dict.has(b"SMask"));
    let cs3 = resolve_colorspace(&imgs3[0].0, &imgs3[0].1.dict).expect("cs3");
    let DecodedPixels::Rgb(got_rgb) =
        decode_image_stream(&imgs3[0].0, &imgs3[0].1, 24, 16, &cs3).expect("decode lossless webp")
    else {
        panic!("expected RGB pixels");
    };
    assert_eq!(got_rgb, lossless_rgb.into_raw());
    mgr.close_doc(&d3.doc_id);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_inline_jpeg_object_lifecycle_redact_and_compress() {
    let dir = std::env::temp_dir().join(format!("rustpdf_jpg_life_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr = DocumentManager::new();

    // Solid red JPEG (first image) and solid green JPEG (replacement image)
    let red_img = ImageBuffer::from_pixel(320, 240, Rgb([230, 30, 30]));
    let red_jpg = encode_baseline_jpeg(&red_img, 92);
    let red_path = dir.join("red.jpg");
    std::fs::write(&red_path, &red_jpg).unwrap();

    let green_img = ImageBuffer::from_pixel(320, 240, Rgb([30, 210, 40]));
    let green_jpg = encode_baseline_jpeg(&green_img, 92);
    let green_path = dir.join("green.jpg");
    std::fs::write(&green_path, &green_jpg).unwrap();

    // Transparent PNG to test replacing transparent PNG -> inline JPEG drops /SMask
    let trans_png = encode_png_rgba(&ImageBuffer::from_fn(32, 32, |x, _| {
        if x < 16 {
            Rgba([0, 0, 0, 0])
        } else {
            Rgba([20, 40, 220, 255])
        }
    }));
    let trans_path = dir.join("trans.png");
    std::fs::write(&trans_path, &trans_png).unwrap();

    // 1. Insert transparent PNG, then replace with inline JPEG -> /SMask gone, /DCTDecode present
    let doc = mgr.create_blank_pdf(400.0, 400.0).expect("blank");
    mgr.insert_image_object(
        &doc.doc_id,
        0,
        &trans_path.to_string_lossy(),
        NormRect {
            x: 0.1,
            y: 0.1,
            w: 0.4,
            h: 0.4,
        },
    )
    .expect("insert trans png");
    let objs0 = mgr.list_page_objects(&doc.doc_id, 0).expect("list 0");
    assert_eq!(objs0.len(), 1);
    mgr.replace_image_object(&doc.doc_id, 0, objs0[0].index, &red_path.to_string_lossy())
        .expect("replace trans png with red jpeg");
    let pdf_after_replace = mgr.get_raw_bytes(&doc.doc_id).expect("after replace");
    let imgs_rep = page_image_streams(&pdf_after_replace, 0);
    assert_eq!(imgs_rep.len(), 1);
    assert_eq!(
        stream_filter_name(&imgs_rep[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );
    assert!(
        !imgs_rep[0].1.dict.has(b"SMask"),
        "replacing transparent PNG with JPEG must clear /SMask"
    );

    // 2. Move and resize JPEG object
    let orig_rect = mgr.list_page_objects(&doc.doc_id, 0).expect("list 1")[0].norm_rect;
    mgr.transform_object(&doc.doc_id, 0, 0, 0.25, 0.2, 1.4, 1.25, 0.0)
        .expect("move and resize jpeg");
    let moved_rect = mgr.list_page_objects(&doc.doc_id, 0).expect("list 2")[0].norm_rect;
    assert!(moved_rect.x > orig_rect.x + 0.15);
    assert!(moved_rect.w > orig_rect.w * 1.2);

    // 3. Replace JPEG object with another JPEG (green)
    mgr.replace_image_object(&doc.doc_id, 0, 0, &green_path.to_string_lossy())
        .expect("replace red jpeg with green jpeg");
    let pdf_green = mgr.get_raw_bytes(&doc.doc_id).expect("green bytes");
    let imgs_green = page_image_streams(&pdf_green, 0);
    assert_eq!(
        stream_filter_name(&imgs_green[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );

    // 4. Delete JPEG object
    mgr.delete_object(&doc.doc_id, 0, 0).expect("delete jpeg");
    assert!(mgr.list_page_objects(&doc.doc_id, 0).expect("list 3").is_empty());
    mgr.close_doc(&doc.doc_id);

    // 5. Redaction on inline-embedded JPEG scrubs inside redaction box while preserving outside pixels
    let d_red = mgr.create_blank_pdf(400.0, 400.0).expect("blank redact");
    mgr.insert_image_object(
        &d_red.doc_id,
        0,
        &red_path.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert red jpeg full page");
    let before_red = mgr.get_raw_bytes(&d_red.doc_id).expect("before redact");
    assert_eq!(
        stream_filter_name(&page_image_streams(&before_red, 0)[0].1).as_deref(),
        Some(b"DCTDecode".as_slice())
    );
    mgr.apply_redactions(
        &d_red.doc_id,
        0,
        &[NormRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        }],
        [0, 0, 0, 255],
    )
    .expect("redact inline jpeg");
    let after_red = mgr.get_raw_bytes(&d_red.doc_id).expect("after redact");
    let rendered_red = render_first_page_rgba(&after_red);
    let (rw, rh) = rendered_red.dimensions();
    let left_px = rendered_red.get_pixel(rw / 4, rh / 2).0;
    assert!(
        left_px[0] < 20 && left_px[1] < 20 && left_px[2] < 20,
        "redacted left half must be black, got {:?}",
        left_px
    );
    assert_red(
        rendered_red.get_pixel((rw * 3) / 4, rh / 2).0,
        "unredacted right half must stay red",
    );
    mgr.close_doc(&d_red.doc_id);

    // 6. Compress PDF containing large inline-embedded JPEG
    let big_img = make_textured_rgb_640x480();
    let big_jpg = encode_baseline_jpeg(&big_img, 95);
    let big_path = dir.join("big.jpg");
    std::fs::write(&big_path, &big_jpg).unwrap();
    let d_cmp = mgr.create_blank_pdf(200.0, 150.0).expect("blank compress");
    mgr.organize_pages(
        &d_cmp.doc_id,
        &[OrganizeStep::ExternalImagePage {
            path: big_path.to_string_lossy().to_string(),
            width_pt: 200.0,
            height_pt: 150.0,
            rotate_delta: 0,
        }],
    )
    .expect("append big jpeg");
    let cmp_res = mgr
        .compress_pdf(&d_cmp.doc_id, CompressPreset::Strong)
        .expect("compress pdf with inline jpeg");
    assert!(cmp_res.compressed_bytes > 0);
    let cmp_bytes = mgr.get_raw_bytes(&d_cmp.doc_id).expect("compressed bytes");
    let rendered_cmp = render_first_page_rgba(&cmp_bytes);
    assert!(rendered_cmp.width() > 0 && rendered_cmp.height() > 0);
    mgr.close_doc(&d_cmp.doc_id);

    let _ = std::fs::remove_dir_all(&dir);
}
