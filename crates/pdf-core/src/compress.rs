use crate::pdfium_ffi::{
    FpdfFileAccess, FpdfPage, OwnedDoc, OwnedPage, PdfiumApi, FPDF_PAGEOBJ_IMAGE,
};
use crate::types::{
    CompressMode, CompressPdfReq, CompressPreset, CompressProgress, PdfError, PdfResult,
    PdfSpaceAudit,
};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use image::codecs::jpeg::JpegEncoder;
use image::{imageops::FilterType, ColorType, ImageBuffer, ImageFormat, Luma, Rgb};
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, SaveOptions, Stream};
use mozjpeg_rs::{Encoder as MozEncoder, Preset as MozPreset, Subsampling, TrellisConfig};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_int, c_ulong, c_void};
use std::io::{Read, Write};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const MAX_DECOMPRESS_BYTES: usize = 128 * 1024 * 1024;
const FORM_RECURSION_LIMIT: usize = 8;

#[derive(Debug, Clone)]
pub struct CompressBytesOutput {
    pub bytes: Vec<u8>,
    pub target_bytes: Option<usize>,
    pub target_met: bool,
    pub effective_dpi: Option<u32>,
    pub effective_quality: Option<u8>,
    pub images_optimized: usize,
    pub duplicates_removed: usize,
    pub junk_bytes_removed: usize,
    pub iterations: usize,
    pub strategy_note: String,
}

struct MemAccess<'a> {
    data: &'a [u8],
}

unsafe extern "C" fn mem_get_block(
    param: *mut c_void,
    position: c_ulong,
    p_buf: *mut u8,
    size: c_ulong,
) -> c_int {
    if param.is_null() || p_buf.is_null() {
        return 0;
    }
    let ma = &*(param as *const MemAccess<'_>);
    let pos = position as usize;
    let sz = size as usize;
    if pos.saturating_add(sz) > ma.data.len() {
        return 0;
    }
    std::ptr::copy_nonoverlapping(ma.data.as_ptr().add(pos), p_buf, sz);
    1
}

fn check_cancelled(cancel: &AtomicBool) -> PdfResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(PdfError::Other("Compression cancelled".to_string()))
    } else {
        Ok(())
    }
}

pub fn encode_jpeg_moz(
    pixels: &[u8],
    w: u32,
    h: u32,
    quality: u8,
    is_gray: bool,
) -> PdfResult<Vec<u8>> {
    let q = quality.clamp(15, 95);
    let mut enc = MozEncoder::new(MozPreset::BaselineBalanced)
        .quality(q)
        .progressive(false)
        .force_baseline(q < 24)
        .trellis(TrellisConfig::default())
        .optimize_huffman(true)
        .overshoot_deringing(true);

    let res = if is_gray {
        enc.encode_gray(pixels, w, h)
    } else {
        enc = enc.subsampling(if q >= 82 {
            Subsampling::S444
        } else {
            Subsampling::S420
        });
        enc.encode_rgb(pixels, w, h)
    };

    if let Ok(bytes) = res {
        return Ok(bytes);
    }

    // Safe fallback to baseline JpegEncoder
    let mut out = Vec::with_capacity(((w * h) as usize / 4).max(8 * 1024));
    let mut fb = JpegEncoder::new_with_quality(&mut out, q);
    let ct = if is_gray {
        ColorType::L8
    } else {
        ColorType::Rgb8
    };
    fb.encode(pixels, w, h, ct.into())?;
    Ok(out)
}

fn encode_bgra_to_jpeg_moz(w: u32, h: u32, bgra: &[u8], quality: u8) -> PdfResult<Vec<u8>> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    encode_jpeg_moz(&rgb, w, h, quality, false)
}

fn otsu_threshold(gray: &[u8]) -> u8 {
    if gray.is_empty() {
        return 180;
    }
    let mut hist = [0u64; 256];
    let step = (gray.len() / 65536).max(1);
    let mut total = 0u64;
    let mut sum_all = 0u64;
    for &g in gray.iter().step_by(step) {
        hist[g as usize] += 1;
        total += 1;
        sum_all += g as u64;
    }
    if total == 0 {
        return 180;
    }

    let mut sum_bg = 0u64;
    let mut weight_bg = 0u64;
    let mut max_var = -1.0f64;
    let mut best_thr = 180u8;

    for t in 0..256usize {
        weight_bg += hist[t];
        if weight_bg == 0 {
            continue;
        }
        let weight_fg = total - weight_bg;
        if weight_fg == 0 {
            break;
        }
        sum_bg += (t as u64) * hist[t];
        let mean_bg = sum_bg as f64 / weight_bg as f64;
        let mean_fg = (sum_all - sum_bg) as f64 / weight_fg as f64;
        let diff = mean_bg - mean_fg;
        let var_between = (weight_bg as f64) * (weight_fg as f64) * diff * diff;
        if var_between > max_var {
            max_var = var_between;
            best_thr = t as u8;
        }
    }
    best_thr.clamp(96, 224)
}

pub fn encode_ccitt_g4(gray: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || w > u16::MAX as u32 || gray.len() != (w as usize) * (h as usize) {
        return None;
    }
    let thr = otsu_threshold(gray);
    let writer = fax::VecWriter::with_capacity(gray.len() / 16);
    let mut enc = fax::encoder::Encoder::new(writer);
    let width_u16 = w as u16;

    for row in gray.chunks_exact(w as usize) {
        enc.encode_line(
            row.iter().map(|&px| {
                if px < thr {
                    fax::Color::Black
                } else {
                    fax::Color::White
                }
            }),
            width_u16,
        )
        .ok()?;
    }
    let writer = enc.finish().ok()?;
    let encoded = writer.finish();
    if encoded.is_empty() {
        None
    } else {
        Some(encoded)
    }
}

fn zlib_compress_level9(raw: &[u8]) -> Option<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::best());
    enc.write_all(raw).ok()?;
    enc.finish().ok()
}

fn zlib_compress_zopfli(raw: &[u8]) -> Option<Vec<u8>> {
    let iters = if raw.len() > 256 * 1024 { 5 } else { 10 };
    let opts = zopfli::Options {
        iteration_count: NonZeroU64::new(iters)?,
        ..zopfli::Options::default()
    };
    let mut out = Vec::with_capacity(raw.len() / 2);
    zopfli::compress(opts, zopfli::Format::Zlib, raw, &mut out).ok()?;
    Some(out)
}

fn zlib_decompress(compressed: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut dec = ZlibDecoder::new(compressed);
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = dec.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > limit {
            return None;
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Some(out)
}

pub fn serialize_lopdf_doc(doc: &mut Document) -> PdfResult<Vec<u8>> {
    let opts = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .max_objects_per_stream(200)
        .compression_level(9)
        .build();
    let mut out = Vec::with_capacity(64 * 1024);
    doc.save_with_options(&mut out, opts)
        .map_err(|e| PdfError::Other(format!("lopdf save_with_options failed: {e}")))?;
    Ok(out)
}

pub fn lopdf_structural_compress(clean_pdf_bytes: &[u8]) -> PdfResult<Vec<u8>> {
    let mut doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;
    doc.prune_objects();
    doc.delete_zero_length_streams();
    let _ = doc.compress();
    serialize_lopdf_doc(&mut doc)
}

fn dict_has_name(dict: &Dictionary, key: &[u8], expected: &[u8]) -> bool {
    dict.get(key)
        .ok()
        .and_then(|o| o.as_name().ok())
        .map(|n| n == expected)
        .unwrap_or(false)
}

fn collect_font_and_icc_ids(doc: &Document) -> (HashSet<ObjectId>, HashSet<ObjectId>) {
    let mut font_ids = HashSet::new();
    let mut icc_ids = HashSet::new();

    for obj in doc.objects.values() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        if dict_has_name(dict, b"Type", b"FontDescriptor") {
            for k in [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"] {
                if let Ok(Object::Reference(id)) = dict.get(k) {
                    font_ids.insert(*id);
                }
            }
        }
        if let Ok(Object::Array(arr)) = dict.get(b"ColorSpace") {
            if arr.first().and_then(|o| o.as_name().ok()) == Some(b"ICCBased") {
                if let Some(Object::Reference(id)) = arr.get(1) {
                    icc_ids.insert(*id);
                }
            }
        }
    }

    for (&id, obj) in &doc.objects {
        if let Object::Stream(s) = obj {
            if let Ok(sub) = s.dict.get(b"Subtype").and_then(|o| o.as_name()) {
                if matches!(
                    sub,
                    b"Type1C" | b"CIDFontType0C" | b"OpenType"
                ) {
                    font_ids.insert(id);
                }
            }
        }
    }

    (font_ids, icc_ids)
}

fn collect_page_and_metadata_ids(
    doc: &Document,
) -> (HashSet<ObjectId>, HashSet<ObjectId>, HashSet<ObjectId>) {
    let mut content_ids = HashSet::new();
    let mut thumb_ids = HashSet::new();
    let mut metadata_ids = HashSet::new();

    for page_id in doc.get_pages().into_values() {
        for cid in doc.get_page_contents(page_id) {
            content_ids.insert(cid);
        }
        if let Ok(page_dict) = doc.get_dictionary(page_id) {
            if let Ok(Object::Reference(tid)) = page_dict.get(b"Thumb") {
                thumb_ids.insert(*tid);
            }
            if let Ok(Object::Reference(mid)) = page_dict.get(b"Metadata") {
                metadata_ids.insert(*mid);
            }
        }
    }

    if let Ok(Object::Reference(root_id)) = doc.trailer.get(b"Root") {
        if let Ok(root_dict) = doc.get_dictionary(*root_id) {
            if let Ok(Object::Reference(mid)) = root_dict.get(b"Metadata") {
                metadata_ids.insert(*mid);
            }
        }
    }

    for (&id, obj) in &doc.objects {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        if let Ok(Object::Reference(mid)) = dict.get(b"Metadata") {
            metadata_ids.insert(*mid);
        }
        if dict_has_name(dict, b"Type", b"Metadata") {
            metadata_ids.insert(id);
        }
    }

    (content_ids, thumb_ids, metadata_ids)
}

fn detect_signatures_in_doc(doc: &Document) -> bool {
    for obj in doc.objects.values() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        if dict_has_name(dict, b"Type", b"Sig") || dict_has_name(dict, b"Type", b"DocTimeStamp") {
            return true;
        }
        if dict.has(b"ByteRange") && dict.has(b"Contents") {
            return true;
        }
        if dict_has_name(dict, b"FT", b"Sig") && dict.has(b"V") {
            return true;
        }
    }
    false
}

fn hash_pdf_object(doc: &Document, obj: &Object, hasher: &mut Sha256, depth: usize) {
    match obj {
        Object::Null => hasher.update([0u8]),
        Object::Boolean(b) => {
            hasher.update([1u8, *b as u8]);
        }
        Object::Integer(i) => {
            hasher.update([2u8]);
            hasher.update(i.to_le_bytes());
        }
        Object::Real(r) => {
            hasher.update([3u8]);
            hasher.update(r.to_bits().to_le_bytes());
        }
        Object::Name(n) => {
            hasher.update([4u8]);
            hasher.update((n.len() as u32).to_le_bytes());
            hasher.update(n);
        }
        Object::String(s, fmt) => {
            let tag = match fmt {
                lopdf::StringFormat::Literal => 5u8,
                lopdf::StringFormat::Hexadecimal => 6u8,
            };
            hasher.update([tag]);
            hasher.update((s.len() as u32).to_le_bytes());
            hasher.update(s);
        }
        Object::Array(arr) => {
            hasher.update([7u8]);
            hasher.update((arr.len() as u32).to_le_bytes());
            for item in arr {
                hash_pdf_object(doc, item, hasher, depth);
            }
        }
        Object::Dictionary(dict) => {
            hasher.update([8u8]);
            let mut keys: Vec<&Vec<u8>> = dict.iter().map(|(k, _)| k).collect();
            keys.sort();
            hasher.update((keys.len() as u32).to_le_bytes());
            for k in keys {
                hasher.update((k.len() as u32).to_le_bytes());
                hasher.update(k);
                if let Ok(v) = dict.get(k) {
                    hash_pdf_object(doc, v, hasher, depth);
                }
            }
        }
        Object::Stream(st) => {
            hasher.update([9u8]);
            let mut keys: Vec<&Vec<u8>> = st.dict.iter().map(|(k, _)| k).collect();
            keys.sort();
            hasher.update((keys.len() as u32).to_le_bytes());
            for k in keys {
                if k.as_slice() == b"Length" {
                    continue;
                }
                hasher.update((k.len() as u32).to_le_bytes());
                hasher.update(k);
                if let Ok(v) = st.dict.get(k) {
                    hash_pdf_object(doc, v, hasher, depth);
                }
            }
            hasher.update((st.content.len() as u64).to_le_bytes());
            hasher.update(&st.content);
        }
        Object::Reference(id) => {
            if depth < 4 {
                if let Ok(resolved) = doc.get_object(*id) {
                    hasher.update([11u8]);
                    hash_pdf_object(doc, resolved, hasher, depth + 1);
                    return;
                }
            }
            hasher.update([10u8]);
            hasher.update(id.0.to_le_bytes());
            hasher.update(id.1.to_le_bytes());
        }
    }
}

fn canonical_stream_hash(doc: &Document, stream: &Stream, ignore_meta_keys: bool) -> [u8; 32] {
    let mut keys: Vec<&Vec<u8>> = stream
        .dict
        .iter()
        .map(|(k, _)| k)
        .filter(|k| {
            k.as_slice() != b"Length"
                && (!ignore_meta_keys
                    || (k.as_slice() != b"Metadata"
                        && k.as_slice() != b"PieceInfo"
                        && k.as_slice() != b"LastModified"))
        })
        .collect();
    keys.sort();
    let mut hasher = Sha256::new();
    for k in keys {
        hasher.update((k.len() as u32).to_le_bytes());
        hasher.update(k);
        if let Ok(v) = stream.dict.get(k) {
            hash_pdf_object(doc, v, &mut hasher, 0);
        }
    }
    hasher.update((stream.content.len() as u64).to_le_bytes());
    hasher.update(&stream.content);
    hasher.finalize().into()
}

fn collect_mask_targets(doc: &Document) -> HashSet<ObjectId> {
    let mut mask_targets = HashSet::new();
    for obj in doc.objects.values() {
        let Object::Stream(s) = obj else {
            continue;
        };
        if !dict_has_name(&s.dict, b"Subtype", b"Image") {
            continue;
        }
        if let Ok(Object::Reference(sid)) = s.dict.get(b"SMask") {
            mask_targets.insert(*sid);
        }
        if let Ok(Object::Reference(mid)) = s.dict.get(b"Mask") {
            mask_targets.insert(*mid);
        }
    }
    mask_targets
}

pub fn audit_pdf_space(clean_pdf_bytes: &[u8], is_encrypted: bool) -> PdfResult<PdfSpaceAudit> {
    let total_bytes = clean_pdf_bytes.len();
    let doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf audit load_mem failed: {e}")))?;

    let has_signatures = detect_signatures_in_doc(&doc);
    let (font_ids, icc_ids) = collect_font_and_icc_ids(&doc);
    let (content_ids, thumb_ids, metadata_ids) = collect_page_and_metadata_ids(&doc);

    let mask_targets = collect_mask_targets(&doc);

    let mut images_bytes = 0usize;
    let mut fonts_bytes = 0usize;
    let mut content_bytes = 0usize;
    let mut metadata_junk_bytes = 0usize;
    let mut counted_stream_bytes = 0usize;
    let mut image_count = 0usize;
    let mut seen_image_hashes: HashSet<[u8; 32]> = HashSet::new();
    let mut seen_mask_hashes: HashSet<[u8; 32]> = HashSet::new();
    let mut duplicate_image_bytes = 0usize;

    for (&id, obj) in &doc.objects {
        let Object::Stream(s) = obj else {
            continue;
        };
        let len = s.content.len();
        counted_stream_bytes = counted_stream_bytes.saturating_add(len);

        if thumb_ids.contains(&id) || metadata_ids.contains(&id) {
            metadata_junk_bytes = metadata_junk_bytes.saturating_add(len);
        } else if dict_has_name(&s.dict, b"Subtype", b"Image") {
            images_bytes = images_bytes.saturating_add(len);
            let h = canonical_stream_hash(&doc, s, true);
            if mask_targets.contains(&id) {
                if !seen_mask_hashes.insert(h) {
                    duplicate_image_bytes = duplicate_image_bytes.saturating_add(len);
                }
            } else {
                image_count += 1;
                if !seen_image_hashes.insert(h) {
                    duplicate_image_bytes = duplicate_image_bytes.saturating_add(len);
                }
            }
        } else if font_ids.contains(&id) {
            fonts_bytes = fonts_bytes.saturating_add(len);
        } else if content_ids.contains(&id) || dict_has_name(&s.dict, b"Subtype", b"Form") {
            content_bytes = content_bytes.saturating_add(len);
        } else if icc_ids.contains(&id) {
            // Color profile counted in other_bytes
        }
    }

    let categorized = images_bytes
        .saturating_add(fonts_bytes)
        .saturating_add(content_bytes)
        .saturating_add(metadata_junk_bytes);
    let other_bytes = total_bytes.saturating_sub(categorized);
    let unique_image_count = seen_image_hashes.len();

    let lossless_savings = duplicate_image_bytes.saturating_add(metadata_junk_bytes);
    let estimated_lossless_bytes = total_bytes.saturating_sub(lossless_savings);

    let unique_img_bytes = images_bytes.saturating_sub(duplicate_image_bytes);
    let est_img_floor = ((unique_img_bytes as f64) * 0.14).round() as usize;
    let non_img_floor = fonts_bytes
        .saturating_add(((content_bytes as f64) * 0.85).round() as usize)
        .saturating_add(((other_bytes as f64) * 0.70).round() as usize)
        .max(2048);
    let estimated_min_bytes = est_img_floor
        .saturating_add(non_img_floor)
        .min(estimated_lossless_bytes)
        .min(total_bytes);

    Ok(PdfSpaceAudit {
        total_bytes,
        images_bytes,
        fonts_bytes,
        content_bytes,
        metadata_junk_bytes,
        other_bytes,
        image_count,
        unique_image_count,
        duplicate_image_bytes,
        has_signatures,
        is_encrypted,
        estimated_lossless_bytes,
        estimated_min_bytes,
    })
}

fn rewrite_references_in_object(obj: &mut Object, remap: &HashMap<ObjectId, ObjectId>) {
    match obj {
        Object::Reference(id) => {
            let mut cur = *id;
            let mut hops = 0;
            while let Some(&next) = remap.get(&cur) {
                if next == cur || hops >= 16 {
                    break;
                }
                cur = next;
                hops += 1;
            }
            *id = cur;
        }
        Object::Array(arr) => {
            for item in arr.iter_mut() {
                rewrite_references_in_object(item, remap);
            }
        }
        Object::Dictionary(dict) => {
            for (_, val) in dict.iter_mut() {
                rewrite_references_in_object(val, remap);
            }
        }
        Object::Stream(stream) => {
            for (_, val) in stream.dict.iter_mut() {
                rewrite_references_in_object(val, remap);
            }
        }
        _ => {}
    }
}

fn lossless_optimize_doc(
    doc: &mut Document,
    strip_metadata_junk: bool,
    deduplicate_streams: bool,
    use_zopfli: bool,
) -> (usize, usize) {
    let mut junk_bytes_removed = 0usize;
    let mut duplicates_removed = 0usize;

    if strip_metadata_junk {
        let mut strip_stream_ids: Vec<ObjectId> = Vec::new();
        for page_id in doc.get_pages().into_values() {
            if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
                for key in [
                    b"Thumb".as_slice(),
                    b"PieceInfo",
                    b"Metadata",
                    b"LastModified",
                ] {
                    if let Some(Object::Reference(rid)) = page_dict.remove(key) {
                        strip_stream_ids.push(rid);
                    }
                }
            }
        }

        if let Ok(Object::Reference(root_id)) = doc.trailer.get(b"Root").cloned() {
            if let Ok(root_dict) = doc.get_dictionary_mut(root_id) {
                for key in [b"PieceInfo".as_slice(), b"Metadata"] {
                    if let Some(Object::Reference(rid)) = root_dict.remove(key) {
                        strip_stream_ids.push(rid);
                    }
                }
            }
        }

        for obj in doc.objects.values_mut() {
            if let Object::Stream(s) = obj {
                let is_xobj_img_or_form = dict_has_name(&s.dict, b"Subtype", b"Image")
                    || dict_has_name(&s.dict, b"Subtype", b"Form");
                if is_xobj_img_or_form {
                    for key in [
                        b"PieceInfo".as_slice(),
                        b"Metadata",
                        b"LastModified",
                    ] {
                        if let Some(Object::Reference(rid)) = s.dict.remove(key) {
                            strip_stream_ids.push(rid);
                        }
                    }
                }
            }
        }

        for rid in strip_stream_ids {
            if let Some(Object::Stream(s)) = doc.objects.get(&rid) {
                junk_bytes_removed = junk_bytes_removed.saturating_add(s.content.len());
            }
        }
        doc.prune_objects();
    }

    if deduplicate_streams {
        let (font_ids, icc_ids) = collect_font_and_icc_ids(doc);
        let mask_targets = collect_mask_targets(doc);

        let apply_remap = |doc: &mut Document, remap: &HashMap<ObjectId, ObjectId>| {
            if remap.is_empty() {
                return;
            }
            let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
            for id in ids {
                if let Some(obj) = doc.objects.get_mut(&id) {
                    rewrite_references_in_object(obj, remap);
                }
            }
            for (_, val) in doc.trailer.iter_mut() {
                rewrite_references_in_object(val, remap);
            }
        };

        // Pass A: deduplicate leaf streams (masks, ICC profiles, fonts) first
        let mut leaf_map: HashMap<([u8; 32], u8), ObjectId> = HashMap::new();
        let mut leaf_remap: HashMap<ObjectId, ObjectId> = HashMap::new();
        for (&id, obj) in &doc.objects {
            let Object::Stream(s) = obj else {
                continue;
            };
            let kind_tag = if mask_targets.contains(&id) && dict_has_name(&s.dict, b"Subtype", b"Image") {
                4u8
            } else if icc_ids.contains(&id) {
                2u8
            } else if font_ids.contains(&id) {
                3u8
            } else {
                continue;
            };
            let hash = canonical_stream_hash(doc, s, false);
            if let Some(&first_id) = leaf_map.get(&(hash, kind_tag)) {
                if first_id != id {
                    leaf_remap.insert(id, first_id);
                    duplicates_removed += 1;
                }
            } else {
                leaf_map.insert((hash, kind_tag), id);
            }
        }
        apply_remap(doc, &leaf_remap);

        // Pass B: deduplicate primary Image XObjects now that leaf /SMask and /ICCBased refs match
        let mut img_map: HashMap<[u8; 32], ObjectId> = HashMap::new();
        let mut img_remap: HashMap<ObjectId, ObjectId> = HashMap::new();
        for (&id, obj) in &doc.objects {
            let Object::Stream(s) = obj else {
                continue;
            };
            if !dict_has_name(&s.dict, b"Subtype", b"Image") || mask_targets.contains(&id) {
                continue;
            }
            let hash = canonical_stream_hash(doc, s, false);
            if let Some(&first_id) = img_map.get(&hash) {
                if first_id != id {
                    img_remap.insert(id, first_id);
                    duplicates_removed += 1;
                }
            } else {
                img_map.insert(hash, id);
            }
        }
        apply_remap(doc, &img_remap);
        if !leaf_remap.is_empty() || !img_remap.is_empty() {
            doc.prune_objects();
        }
    }

    doc.delete_zero_length_streams();
    let _ = doc.compress();

    // Tighten single-filter FlateDecode non-image streams (level 9 or Zopfli when requested)
    let stream_ids: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter_map(|(&id, obj)| match obj {
            Object::Stream(s) if !dict_has_name(&s.dict, b"Subtype", b"Image") => Some(id),
            _ => None,
        })
        .collect();

    let updates: Vec<(ObjectId, Vec<u8>)> = stream_ids
        .par_iter()
        .filter_map(|&id| {
            let Some(Object::Stream(s)) = doc.objects.get(&id) else {
                return None;
            };
            if s.dict.has(b"DecodeParms") {
                return None;
            }
            let is_single_flate = match s.dict.get(b"Filter") {
                Ok(Object::Name(n)) => n == b"FlateDecode",
                Ok(Object::Array(a)) if a.len() == 1 => {
                    a[0].as_name().ok() == Some(b"FlateDecode")
                }
                _ => false,
            };
            if !is_single_flate || s.content.len() < 64 {
                return None;
            }
            let raw = zlib_decompress(&s.content, MAX_DECOMPRESS_BYTES)?;
            let best = if use_zopfli && raw.len() <= 2 * 1024 * 1024 {
                zlib_compress_zopfli(&raw).or_else(|| zlib_compress_level9(&raw))?
            } else {
                zlib_compress_level9(&raw)?
            };
            if best.len() < s.content.len() {
                Some((id, best))
            } else {
                None
            }
        })
        .collect();

    for (id, compressed) in updates {
        if let Some(Object::Stream(s)) = doc.objects.get_mut(&id) {
            s.set_content(compressed);
        }
    }

    (duplicates_removed, junk_bytes_removed)
}

#[derive(Clone, Copy)]
struct Matrix2D {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Matrix2D {
    fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// PDF post-multiplies row vectors: v' = v * M_local * M_current
    fn concat(local: Self, current: Self) -> Self {
        Self {
            a: local.a * current.a + local.b * current.c,
            b: local.a * current.b + local.b * current.d,
            c: local.c * current.a + local.d * current.c,
            d: local.c * current.b + local.d * current.d,
            e: local.e * current.a + local.f * current.c + current.e,
            f: local.e * current.b + local.f * current.d + current.f,
        }
    }

    fn disp_inches(self) -> (f32, f32) {
        let w_pt = (self.a * self.a + self.b * self.b).sqrt();
        let h_pt = (self.c * self.c + self.d * self.d).sqrt();
        ((w_pt / 72.0).max(0.05), (h_pt / 72.0).max(0.05))
    }
}

fn collect_xobject_map_from_dict(doc: &Document, dict: &Dictionary) -> HashMap<Vec<u8>, ObjectId> {
    let mut map = HashMap::new();
    let xobj_obj = match dict.get(b"XObject") {
        Ok(Object::Reference(id)) => doc.get_object(*id).ok(),
        Ok(obj) => Some(obj),
        Err(_) => None,
    };
    if let Some(Object::Dictionary(xd)) = xobj_obj {
        for (name, val) in xd {
            if let Ok(id) = val.as_reference() {
                map.insert(name.clone(), id);
            }
        }
    }
    map
}

/// Returns the effective `/Resources` dictionary for `page_id` per ISO 32000-1 §7.7.3.4:
/// if the page itself carries `/Resources`, ONLY that dictionary is used; otherwise the nearest
/// ancestor `/Pages` node carrying `/Resources` is used. Dictionaries are never merged.
pub(crate) fn effective_page_resources<'a>(
    doc: &'a Document,
    page_id: ObjectId,
) -> Option<&'a Dictionary> {
    let mut cur = page_id;
    let mut visited = HashSet::new();
    for _ in 0..64 {
        if !visited.insert(cur) {
            break;
        }
        let dict = doc.get_dictionary(cur).ok()?;
        if let Ok(res_obj) = dict.get(b"Resources") {
            return match res_obj {
                Object::Reference(rid) => doc.get_dictionary(*rid).ok(),
                Object::Dictionary(d) => Some(d),
                _ => None,
            };
        }
        cur = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

pub(crate) fn collect_page_xobjects(doc: &Document, page_id: ObjectId) -> HashMap<Vec<u8>, ObjectId> {
    effective_page_resources(doc, page_id)
        .map(|d| collect_xobject_map_from_dict(doc, d))
        .unwrap_or_default()
}

fn parse_matrix_6(objs: &[Object]) -> Option<Matrix2D> {
    if objs.len() < 6 {
        return None;
    }
    Some(Matrix2D {
        a: objs[0].as_float().ok()?,
        b: objs[1].as_float().ok()?,
        c: objs[2].as_float().ok()?,
        d: objs[3].as_float().ok()?,
        e: objs[4].as_float().ok()?,
        f: objs[5].as_float().ok()?,
    })
}

fn walk_content_for_images(
    doc: &Document,
    content_bytes: &[u8],
    xobjects: &HashMap<Vec<u8>, ObjectId>,
    initial_ctm: Matrix2D,
    max_disp_in: &mut HashMap<ObjectId, (f32, f32)>,
    visited_forms: &mut HashSet<ObjectId>,
    depth: usize,
) {
    if depth > FORM_RECURSION_LIMIT {
        return;
    }
    let Ok(parsed) = Content::decode(content_bytes) else {
        return;
    };
    let mut stack: Vec<Matrix2D> = Vec::with_capacity(16);
    let mut ctm = initial_ctm;

    for op in &parsed.operations {
        match op.operator.as_str() {
            "q" => stack.push(ctm),
            "Q" => {
                if let Some(prev) = stack.pop() {
                    ctm = prev;
                }
            }
            "cm" => {
                if let Some(m) = parse_matrix_6(&op.operands) {
                    ctm = Matrix2D::concat(m, ctm);
                }
            }
            "Do" => {
                let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else {
                    continue;
                };
                let Some(&target_id) = xobjects.get(name) else {
                    continue;
                };
                let Ok(Object::Stream(stream)) = doc.get_object(target_id) else {
                    continue;
                };
                if dict_has_name(&stream.dict, b"Subtype", b"Image") {
                    let (wi, hi) = ctm.disp_inches();
                    let entry = max_disp_in.entry(target_id).or_insert((wi, hi));
                    entry.0 = entry.0.max(wi);
                    entry.1 = entry.1.max(hi);
                } else if dict_has_name(&stream.dict, b"Subtype", b"Form")
                    && !visited_forms.contains(&target_id)
                {
                    if let Ok(form_bytes) = stream.decompressed_content_with_limit(MAX_DECOMPRESS_BYTES)
                    {
                        let form_mat = match stream.dict.get(b"Matrix") {
                            Ok(Object::Array(arr)) => parse_matrix_6(arr).unwrap_or_else(Matrix2D::identity),
                            _ => Matrix2D::identity(),
                        };
                        let child_ctm = Matrix2D::concat(form_mat, ctm);
                        let mut child_xobjs = xobjects.clone();
                        match stream.dict.get(b"Resources") {
                            Ok(Object::Reference(rid)) => {
                                if let Ok(rd) = doc.get_dictionary(*rid) {
                                    child_xobjs.extend(collect_xobject_map_from_dict(doc, rd));
                                }
                            }
                            Ok(Object::Dictionary(rd)) => {
                                child_xobjs.extend(collect_xobject_map_from_dict(doc, rd));
                            }
                            _ => {}
                        }
                        visited_forms.insert(target_id);
                        walk_content_for_images(
                            doc,
                            &form_bytes,
                            &child_xobjs,
                            child_ctm,
                            max_disp_in,
                            visited_forms,
                            depth + 1,
                        );
                        visited_forms.remove(&target_id);
                    }
                }
            }
            _ => {}
        }
    }
}

fn compute_image_display_inches(doc: &Document) -> HashMap<ObjectId, (f32, f32)> {
    let mut max_disp_in = HashMap::new();
    let mut visited_forms = HashSet::new();
    for page_id in doc.get_pages().into_values() {
        let content_bytes = doc
            .get_page_content_with_limit(page_id, MAX_DECOMPRESS_BYTES)
            .unwrap_or_default();
        if content_bytes.is_empty() {
            continue;
        }
        let xobjs = collect_page_xobjects(doc, page_id);
        if xobjs.is_empty() {
            continue;
        }
        walk_content_for_images(
            doc,
            &content_bytes,
            &xobjs,
            Matrix2D::identity(),
            &mut max_disp_in,
            &mut visited_forms,
            0,
        );
    }
    max_disp_in
}

#[derive(Clone)]
pub(crate) enum ResolvedColorSpace {
    Rgb { preserved_cs: Option<Object> },
    Gray { preserved_cs: Option<Object> },
    IndexedRgb(Vec<[u8; 3]>),
    IndexedGray(Vec<u8>),
}

fn resolve_base_channels(doc: &Document, obj: &Object) -> Option<(usize, Option<Object>)> {
    let resolved = match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    match resolved {
        Object::Name(n) if n == b"DeviceRGB" => Some((3, None)),
        Object::Name(n) if n == b"DeviceGray" => Some((1, None)),
        Object::Array(arr) => {
            let head = arr.first()?.as_name().ok()?;
            if head == b"CalRGB" {
                Some((3, Some(obj.clone())))
            } else if head == b"CalGray" {
                Some((1, Some(obj.clone())))
            } else if head == b"ICCBased" {
                let prof_ref = arr.get(1)?.as_reference().ok()?;
                let Object::Stream(prof_s) = doc.get_object(prof_ref).ok()? else {
                    return None;
                };
                let n = prof_s.dict.get(b"N").ok()?.as_i64().ok()?;
                if n == 3 {
                    Some((3, Some(obj.clone())))
                } else if n == 1 {
                    Some((1, Some(obj.clone())))
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(crate) fn resolve_colorspace(doc: &Document, dict: &Dictionary) -> Option<ResolvedColorSpace> {
    let cs_obj = dict.get(b"ColorSpace").ok()?;
    if let Some((ch, preserved_cs)) = resolve_base_channels(doc, cs_obj) {
        return match ch {
            3 => Some(ResolvedColorSpace::Rgb { preserved_cs }),
            1 => Some(ResolvedColorSpace::Gray { preserved_cs }),
            _ => None,
        };
    }

    let resolved = match cs_obj {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    let Object::Array(arr) = resolved else {
        return None;
    };
    if arr.len() < 4 || arr[0].as_name().ok()? != b"Indexed" {
        return None;
    }
    let (base_ch, _) = resolve_base_channels(doc, &arr[1])?;
    let hival = arr[2].as_i64().ok()?;
    if !(0..=255).contains(&hival) {
        return None;
    }
    let count = (hival as usize) + 1;
    let lookup_bytes = match &arr[3] {
        Object::String(bytes, _) => bytes.clone(),
        Object::Reference(id) => match doc.get_object(*id).ok()? {
            Object::Stream(s) => s.decompressed_content_with_limit(MAX_DECOMPRESS_BYTES).ok()?,
            Object::String(bytes, _) => bytes.clone(),
            _ => return None,
        },
        Object::Stream(s) => s.decompressed_content_with_limit(MAX_DECOMPRESS_BYTES).ok()?,
        _ => return None,
    };
    let needed = count * base_ch;
    if lookup_bytes.len() < needed {
        return None;
    }
    if base_ch == 3 {
        let mut pal = Vec::with_capacity(count);
        for c in lookup_bytes[..needed].chunks_exact(3) {
            pal.push([c[0], c[1], c[2]]);
        }
        Some(ResolvedColorSpace::IndexedRgb(pal))
    } else if base_ch == 1 {
        Some(ResolvedColorSpace::IndexedGray(
            lookup_bytes[..needed].to_vec(),
        ))
    } else {
        None
    }
}

pub(crate) fn has_non_default_decode(dict: &Dictionary) -> bool {
    let Ok(dec) = dict.get(b"Decode") else {
        return false;
    };
    let Ok(arr) = dec.as_array() else {
        return true;
    };
    match arr.len() {
        2 => {
            let a = arr[0].as_float().unwrap_or(-1.0);
            let b = arr[1].as_float().unwrap_or(-1.0);
            !((a - 0.0).abs() < 1e-4 && ((b - 1.0).abs() < 1e-4 || (b - 255.0).abs() < 1e-4))
        }
        6 => {
            for idx in (0..6).step_by(2) {
                let a = arr[idx].as_float().unwrap_or(-1.0);
                let b = arr[idx + 1].as_float().unwrap_or(-1.0);
                if (a - 0.0).abs() >= 1e-4 || (b - 1.0).abs() >= 1e-4 {
                    return true;
                }
            }
            false
        }
        _ => true,
    }
}

#[derive(Clone)]
pub(crate) enum DecodedPixels {
    Rgb(Vec<u8>),
    Gray(Vec<u8>),
}

fn filter_list(dict: &Dictionary) -> Vec<Vec<u8>> {
    match dict.get(b"Filter") {
        Ok(Object::Name(n)) => vec![n.clone()],
        Ok(Object::Array(arr)) => arr
            .iter()
            .filter_map(|o| o.as_name().ok().map(|s| s.to_vec()))
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn decode_image_stream(
    _doc: &Document,
    stream: &Stream,
    w: u32,
    h: u32,
    cs: &ResolvedColorSpace,
) -> Option<DecodedPixels> {
    let filters = filter_list(&stream.dict);
    let px_count = (w as usize).checked_mul(h as usize)?;

    let raw_or_jpeg = match filters.as_slice() {
        [] => (false, stream.content.clone()),
        [f] if f.as_slice() == b"FlateDecode" => {
            let dec = stream
                .decompressed_content_with_limit(MAX_DECOMPRESS_BYTES)
                .ok()?;
            (false, dec)
        }
        [f] if f.as_slice() == b"DCTDecode" => (true, stream.content.clone()),
        [f1, f2] if f1.as_slice() == b"FlateDecode" && f2.as_slice() == b"DCTDecode" => {
            let dec = zlib_decompress(&stream.content, MAX_DECOMPRESS_BYTES)?;
            (true, dec)
        }
        _ => return None,
    };

    if raw_or_jpeg.0 {
        let dyn_img =
            image::load_from_memory_with_format(&raw_or_jpeg.1, ImageFormat::Jpeg).ok()?;
        if dyn_img.width() != w || dyn_img.height() != h {
            return None;
        }
        return match cs {
            ResolvedColorSpace::Gray { .. } => {
                Some(DecodedPixels::Gray(dyn_img.into_luma8().into_raw()))
            }
            ResolvedColorSpace::Rgb { .. } => {
                Some(DecodedPixels::Rgb(dyn_img.into_rgb8().into_raw()))
            }
            _ => None,
        };
    }

    let raw = raw_or_jpeg.1;
    match cs {
        ResolvedColorSpace::Rgb { .. } => {
            if raw.len() == px_count * 3 {
                Some(DecodedPixels::Rgb(raw))
            } else {
                None
            }
        }
        ResolvedColorSpace::Gray { .. } => {
            if raw.len() == px_count {
                Some(DecodedPixels::Gray(raw))
            } else {
                None
            }
        }
        ResolvedColorSpace::IndexedRgb(pal) => {
            if raw.len() != px_count {
                return None;
            }
            let mut rgb = Vec::with_capacity(px_count * 3);
            for &idx in &raw {
                let c = pal.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                rgb.extend_from_slice(&c);
            }
            Some(DecodedPixels::Rgb(rgb))
        }
        ResolvedColorSpace::IndexedGray(pal) => {
            if raw.len() != px_count {
                return None;
            }
            let mut gray = Vec::with_capacity(px_count);
            for &idx in &raw {
                gray.push(pal.get(idx as usize).copied().unwrap_or(0));
            }
            Some(DecodedPixels::Gray(gray))
        }
    }
}

fn analyze_pixels(pixels: &DecodedPixels, w: u32, h: u32, has_smask: bool) -> (bool, bool, f32) {
    let px_count = (w as usize) * (h as usize);
    let step = (px_count / 16384).max(1);

    let (is_gray, luma_samples): (bool, Vec<u8>) = match pixels {
        DecodedPixels::Gray(g) => {
            let samples = g.iter().copied().step_by(step).collect();
            (true, samples)
        }
        DecodedPixels::Rgb(rgb) => {
            let mut near_gray = 0usize;
            let mut total = 0usize;
            let mut samples = Vec::with_capacity(px_count / step + 1);
            for px in rgb.chunks_exact(3).step_by(step) {
                let max_c = px[0].max(px[1]).max(px[2]);
                let min_c = px[0].min(px[1]).min(px[2]);
                if max_c - min_c <= 8 {
                    near_gray += 1;
                }
                total += 1;
                let l = ((77u32 * px[0] as u32 + 150u32 * px[1] as u32 + 29u32 * px[2] as u32)
                    >> 8) as u8;
                samples.push(l);
            }
            let is_g = total > 0 && (near_gray * 1000 / total) >= 985;
            (is_g, samples)
        }
    };

    let mut near_white = 0usize;
    let mut near_black = 0usize;
    let total_s = luma_samples.len().max(1);
    for &l in &luma_samples {
        if l >= 210 {
            near_white += 1;
        } else if l <= 85 {
            near_black += 1;
        }
    }
    let bimodal_pct = ((near_white + near_black) * 100) / total_s;
    let black_pct = (near_black * 1000) / total_s;
    let white_pct = (near_white * 100) / total_s;
    let is_bilevel_scan =
        is_gray && !has_smask && w >= 300 && h >= 300 && bimodal_pct >= 93 && black_pct >= 3 && white_pct >= 45;

    // Edge density on a 96x96 coarse grid
    let gw = (w as usize).min(96).max(2);
    let gh = (h as usize).min(96).max(2);
    let mut grid = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        let y = (gy * (h as usize)) / gh;
        for gx in 0..gw {
            let x = (gx * (w as usize)) / gw;
            let idx = y * (w as usize) + x;
            let l = match pixels {
                DecodedPixels::Gray(g) => g[idx],
                DecodedPixels::Rgb(rgb) => {
                    let o = idx * 3;
                    ((77u32 * rgb[o] as u32 + 150u32 * rgb[o + 1] as u32 + 29u32 * rgb[o + 2] as u32)
                        >> 8) as u8
                }
            };
            grid.push(l);
        }
    }
    let mut edges = 0usize;
    let mut pairs = 0usize;
    for gy in 0..gh {
        for gx in 0..gw {
            let cur = grid[gy * gw + gx] as i32;
            if gx + 1 < gw {
                pairs += 1;
                if (cur - grid[gy * gw + gx + 1] as i32).abs() >= 35 {
                    edges += 1;
                }
            }
            if gy + 1 < gh {
                pairs += 1;
                if (cur - grid[(gy + 1) * gw + gx] as i32).abs() >= 35 {
                    edges += 1;
                }
            }
        }
    }
    let edge_ratio = if pairs > 0 {
        (edges as f32) / (pairs as f32)
    } else {
        0.0
    };
    let edge_score = (edge_ratio / 0.14).clamp(0.0, 1.0);

    (is_gray, is_bilevel_scan, edge_score)
}

#[derive(Clone)]
struct ImageCandidate {
    obj_id: ObjectId,
    smask_id: Option<ObjectId>,
    smask_opaque: bool,
    lock_dimensions: bool,
    w: u32,
    h: u32,
    eff_dpi: f32,
    orig_bytes: usize,
    smask_orig_bytes: usize,
    pixels: DecodedPixels,
    smask_alpha: Option<Vec<u8>>,
    preserved_cs: Option<Object>,
    is_gray: bool,
    is_bilevel_scan: bool,
    edge_score: f32,
}

#[derive(Clone)]
enum ReencodedPayload {
    JpegRgb {
        w: u32,
        h: u32,
        jpeg: Vec<u8>,
        smask_flate: Option<Vec<u8>>,
        preserved_cs: Option<Object>,
    },
    JpegGray {
        w: u32,
        h: u32,
        jpeg: Vec<u8>,
        smask_flate: Option<Vec<u8>>,
    },
    CcittG4 {
        w: u32,
        h: u32,
        g4: Vec<u8>,
    },
}

impl ReencodedPayload {
    fn total_bytes(&self) -> usize {
        match self {
            Self::JpegRgb {
                jpeg, smask_flate, ..
            }
            | Self::JpegGray {
                jpeg, smask_flate, ..
            } => jpeg.len() + smask_flate.as_ref().map_or(0, |v| v.len()),
            Self::CcittG4 { g4, .. } => g4.len(),
        }
    }
}

fn extract_image_candidates(doc: &Document) -> Vec<ImageCandidate> {
    let max_disp_in = compute_image_display_inches(doc);
    let mut smask_refcounts: HashMap<ObjectId, usize> = HashMap::new();
    let mut forbidden_targets: HashSet<ObjectId> = HashSet::new();

    for obj in doc.objects.values() {
        let Object::Stream(s) = obj else {
            continue;
        };
        if !dict_has_name(&s.dict, b"Subtype", b"Image") {
            continue;
        }
        if let Ok(Object::Reference(sid)) = s.dict.get(b"SMask") {
            *smask_refcounts.entry(*sid).or_insert(0) += 1;
            forbidden_targets.insert(*sid);
        }
        if let Ok(Object::Reference(mid)) = s.dict.get(b"Mask") {
            forbidden_targets.insert(*mid);
        }
    }

    let mut out = Vec::new();
    for (&id, obj) in &doc.objects {
        let Object::Stream(s) = obj else {
            continue;
        };
        if !dict_has_name(&s.dict, b"Subtype", b"Image") {
            continue;
        }
        if forbidden_targets.contains(&id) {
            continue;
        }
        if s.dict
            .get(b"ImageMask")
            .ok()
            .and_then(|o| o.as_bool().ok())
            .unwrap_or(false)
        {
            continue;
        }
        if s.dict.has(b"Mask") {
            continue;
        }
        let Ok(w_i64) = s.dict.get(b"Width").and_then(|o| o.as_i64()) else {
            continue;
        };
        let Ok(h_i64) = s.dict.get(b"Height").and_then(|o| o.as_i64()) else {
            continue;
        };
        if w_i64 < 48 || h_i64 < 48 || w_i64 > 24000 || h_i64 > 24000 {
            continue;
        }
        let w = w_i64 as u32;
        let h = h_i64 as u32;
        if s.content.len() <= 4096 {
            continue;
        }
        let bpc = s
            .dict
            .get(b"BitsPerComponent")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(8);
        if bpc != 8 {
            continue;
        }
        if has_non_default_decode(&s.dict) {
            continue;
        }
        let Some(cs) = resolve_colorspace(doc, &s.dict) else {
            continue;
        };

        let mut smask_id: Option<ObjectId> = None;
        let mut smask_opaque = false;
        let mut smask_alpha: Option<Vec<u8>> = None;
        let mut smask_orig_bytes = 0usize;
        let mut lock_dimensions = false;

        if let Ok(sm_obj) = s.dict.get(b"SMask") {
            if let Ok(sid) = sm_obj.as_reference() {
                let refcnt = smask_refcounts.get(&sid).copied().unwrap_or(0);
                if refcnt == 1 {
                    if let Ok(Object::Stream(sm)) = doc.get_object(sid) {
                        let sw = sm.dict.get(b"Width").and_then(|o| o.as_i64()).unwrap_or(0);
                        let sh = sm.dict.get(b"Height").and_then(|o| o.as_i64()).unwrap_or(0);
                        let sbpc = sm
                            .dict
                            .get(b"BitsPerComponent")
                            .and_then(|o| o.as_i64())
                            .unwrap_or(8);
                        let sm_filters = filter_list(&sm.dict);
                        let sm_cs_gray = dict_has_name(&sm.dict, b"ColorSpace", b"DeviceGray");
                        let sm_ok_filter = sm_filters.is_empty()
                            || (sm_filters.len() == 1 && sm_filters[0].as_slice() == b"FlateDecode");
                        if sw == w_i64
                            && sh == h_i64
                            && sbpc == 8
                            && sm_cs_gray
                            && sm_ok_filter
                            && !has_non_default_decode(&sm.dict)
                        {
                            if let Ok(raw_alpha) =
                                sm.decompressed_content_with_limit(MAX_DECOMPRESS_BYTES)
                            {
                                if raw_alpha.len() == (w as usize) * (h as usize) {
                                    smask_id = Some(sid);
                                    smask_orig_bytes = sm.content.len();
                                    if raw_alpha.iter().all(|&a| a >= 253) {
                                        smask_opaque = true;
                                        smask_alpha = None;
                                    } else {
                                        smask_alpha = Some(raw_alpha);
                                    }
                                } else {
                                    lock_dimensions = true;
                                }
                            } else {
                                lock_dimensions = true;
                            }
                        } else {
                            lock_dimensions = true;
                        }
                    } else {
                        lock_dimensions = true;
                    }
                } else {
                    lock_dimensions = true;
                }
            } else {
                lock_dimensions = true;
            }
        }

        let Some(pixels) = decode_image_stream(doc, s, w, h, &cs) else {
            continue;
        };

        let (disp_w_in, disp_h_in) = max_disp_in.get(&id).copied().unwrap_or((8.27, 11.69));
        let eff_dpi = ((w as f32) / disp_w_in)
            .max((h as f32) / disp_h_in)
            .max(72.0);
        let (is_gray, is_bilevel_scan, edge_score) =
            analyze_pixels(&pixels, w, h, s.dict.has(b"SMask") && !smask_opaque);

        let preserved_cs = match cs {
            ResolvedColorSpace::Rgb { preserved_cs } | ResolvedColorSpace::Gray { preserved_cs } => {
                preserved_cs
            }
            _ => None,
        };

        out.push(ImageCandidate {
            obj_id: id,
            smask_id,
            smask_opaque,
            lock_dimensions,
            w,
            h,
            eff_dpi,
            orig_bytes: s.content.len(),
            smask_orig_bytes,
            pixels,
            smask_alpha,
            preserved_cs,
            is_gray,
            is_bilevel_scan,
            edge_score,
        });
    }

    out
}

fn ladder_params(t: f32) -> (f32, u8) {
    let t = t.clamp(0.0, 1.0);
    if t >= 0.75 {
        let u = (t - 0.75) / 0.25;
        (200.0 + u * 100.0, (74.0 + u * 16.0).round() as u8)
    } else if t >= 0.45 {
        let u = (t - 0.45) / 0.30;
        (135.0 + u * 65.0, (58.0 + u * 16.0).round() as u8)
    } else if t >= 0.18 {
        let u = (t - 0.18) / 0.27;
        (92.0 + u * 43.0, (42.0 + u * 16.0).round() as u8)
    } else {
        let u = t / 0.18;
        (64.0 + u * 28.0, (24.0 + u * 18.0).round() as u8)
    }
}

fn rgb_to_luma(rgb: &[u8]) -> Vec<u8> {
    let mut g = Vec::with_capacity(rgb.len() / 3);
    for px in rgb.chunks_exact(3) {
        g.push(((77u32 * px[0] as u32 + 150u32 * px[1] as u32 + 29u32 * px[2] as u32) >> 8) as u8);
    }
    g
}

fn encode_candidate_at_t(
    cand: &ImageCandidate,
    base_t: f32,
    allow_grayscale: bool,
    allow_bilevel_scans: bool,
    use_zopfli: bool,
) -> Option<ReencodedPayload> {
    let t_i = (base_t + 0.14 * cand.edge_score * (1.0 - base_t)).clamp(0.0, 1.0);
    let (target_dpi, jpeg_q) = ladder_params(t_i);

    let (nw, nh) = if cand.lock_dimensions || cand.eff_dpi <= target_dpi * 1.08 {
        (cand.w, cand.h)
    } else {
        let scale = (target_dpi / cand.eff_dpi).clamp(0.14, 0.96);
        (
            ((cand.w as f32) * scale).round().max(32.0) as u32,
            ((cand.h as f32) * scale).round().max(32.0) as u32,
        )
    };

    // Optional bi-level CCITT G4 path for scanned text pages
    if allow_bilevel_scans && cand.is_bilevel_scan && cand.smask_alpha.is_none() {
        let (bw, bh) = if cand.eff_dpi > 220.0 {
            let scale = (200.0 / cand.eff_dpi).clamp(0.45, 0.95);
            (
                ((cand.w as f32) * scale).round().max(64.0) as u32,
                ((cand.h as f32) * scale).round().max(64.0) as u32,
            )
        } else {
            (cand.w, cand.h)
        };
        let gray_src = match &cand.pixels {
            DecodedPixels::Gray(g) => g.clone(),
            DecodedPixels::Rgb(rgb) => rgb_to_luma(rgb),
        };
        let gray_sized = if bw != cand.w || bh != cand.h {
            ImageBuffer::<Luma<u8>, Vec<u8>>::from_raw(cand.w, cand.h, gray_src)
                .map(|ib| image::imageops::resize(&ib, bw, bh, FilterType::CatmullRom).into_raw())
        } else {
            Some(gray_src)
        };
        if let Some(gs) = gray_sized {
            if let Some(g4) = encode_ccitt_g4(&gs, bw, bh) {
                if g4.len() < cand.orig_bytes {
                    return Some(ReencodedPayload::CcittG4 { w: bw, h: bh, g4 });
                }
            }
        }
    }

    let encode_smask = |target_w: u32, target_h: u32| -> Option<Vec<u8>> {
        let alpha = cand.smask_alpha.as_ref()?;
        let sized = if target_w != cand.w || target_h != cand.h {
            let ib = ImageBuffer::<Luma<u8>, Vec<u8>>::from_raw(cand.w, cand.h, alpha.clone())?;
            image::imageops::resize(&ib, target_w, target_h, FilterType::CatmullRom).into_raw()
        } else {
            alpha.clone()
        };
        if use_zopfli && sized.len() <= 2 * 1024 * 1024 {
            zlib_compress_zopfli(&sized).or_else(|| zlib_compress_level9(&sized))
        } else {
            zlib_compress_level9(&sized)
        }
    };

    let want_gray = match &cand.pixels {
        DecodedPixels::Gray(_) => true,
        DecodedPixels::Rgb(_) => cand.is_gray || allow_grayscale,
    };

    let payload = if want_gray {
        let gray_raw = match &cand.pixels {
            DecodedPixels::Gray(g) => g.clone(),
            DecodedPixels::Rgb(rgb) => rgb_to_luma(rgb),
        };
        let gray_resized = if nw != cand.w || nh != cand.h {
            let ib = ImageBuffer::<Luma<u8>, Vec<u8>>::from_raw(cand.w, cand.h, gray_raw)?;
            image::imageops::resize(&ib, nw, nh, FilterType::CatmullRom).into_raw()
        } else {
            gray_raw
        };
        let jpeg = encode_jpeg_moz(&gray_resized, nw, nh, jpeg_q, true).ok()?;
        let smask_flate = if cand.smask_alpha.is_some() {
            Some(encode_smask(nw, nh)?)
        } else {
            None
        };
        ReencodedPayload::JpegGray {
            w: nw,
            h: nh,
            jpeg,
            smask_flate,
        }
    } else {
        let DecodedPixels::Rgb(rgb) = &cand.pixels else {
            return None;
        };
        let rgb_resized = if nw != cand.w || nh != cand.h {
            let ib = ImageBuffer::<Rgb<u8>, Vec<u8>>::from_raw(cand.w, cand.h, rgb.clone())?;
            image::imageops::resize(&ib, nw, nh, FilterType::CatmullRom).into_raw()
        } else {
            rgb.clone()
        };
        let jpeg = encode_jpeg_moz(&rgb_resized, nw, nh, jpeg_q, false).ok()?;
        let smask_flate = if cand.smask_alpha.is_some() {
            Some(encode_smask(nw, nh)?)
        } else {
            None
        };
        ReencodedPayload::JpegRgb {
            w: nw,
            h: nh,
            jpeg,
            smask_flate,
            preserved_cs: cand.preserved_cs.clone(),
        }
    };

    let orig_pair = cand.orig_bytes.saturating_add(cand.smask_orig_bytes);
    if payload.total_bytes() < orig_pair {
        Some(payload)
    } else {
        None
    }
}

struct TrialOutcome {
    total_img_bytes: usize,
    optimized_count: usize,
    payloads: Vec<Option<ReencodedPayload>>,
}

fn evaluate_candidates_at_t(
    candidates: &[ImageCandidate],
    t: f32,
    allow_grayscale: bool,
    allow_bilevel_scans: bool,
    use_zopfli: bool,
) -> TrialOutcome {
    let payloads: Vec<Option<ReencodedPayload>> = candidates
        .par_iter()
        .map(|c| encode_candidate_at_t(c, t, allow_grayscale, allow_bilevel_scans, use_zopfli))
        .collect();

    let mut total_img_bytes = 0usize;
    let mut optimized_count = 0usize;
    for (c, p) in candidates.iter().zip(payloads.iter()) {
        if let Some(ref payload) = p {
            total_img_bytes = total_img_bytes.saturating_add(payload.total_bytes());
            optimized_count += 1;
        } else {
            total_img_bytes =
                total_img_bytes.saturating_add(c.orig_bytes.saturating_add(c.smask_orig_bytes));
        }
    }
    TrialOutcome {
        total_img_bytes,
        optimized_count,
        payloads,
    }
}

fn apply_payloads_to_doc(
    base_doc: &Document,
    candidates: &[ImageCandidate],
    payloads: &[Option<ReencodedPayload>],
) -> PdfResult<Vec<u8>> {
    let mut doc = base_doc.clone();
    for (cand, opt_payload) in candidates.iter().zip(payloads.iter()) {
        let Some(payload) = opt_payload else {
            continue;
        };
        match payload {
            ReencodedPayload::JpegRgb {
                w,
                h,
                jpeg,
                smask_flate,
                preserved_cs,
            } => {
                if let Some(Object::Stream(s)) = doc.objects.get_mut(&cand.obj_id) {
                    s.dict.remove(b"DecodeParms");
                    s.dict.remove(b"Decode");
                    if cand.smask_opaque {
                        s.dict.remove(b"SMask");
                    }
                    s.dict.set("Type", "XObject");
                    s.dict.set("Subtype", "Image");
                    s.dict.set("Width", *w as i64);
                    s.dict.set("Height", *h as i64);
                    s.dict.set("BitsPerComponent", 8i64);
                    s.dict.set("Filter", "DCTDecode");
                    if let Some(cs_obj) = preserved_cs {
                        s.dict.set("ColorSpace", cs_obj.clone());
                    } else {
                        s.dict.set("ColorSpace", "DeviceRGB");
                    }
                    s.set_content(jpeg.clone());
                }
                if let (Some(sid), Some(sm_bytes)) = (cand.smask_id, smask_flate) {
                    if let Some(Object::Stream(sm)) = doc.objects.get_mut(&sid) {
                        sm.dict.remove(b"DecodeParms");
                        sm.dict.remove(b"Decode");
                        sm.dict.set("Type", "XObject");
                        sm.dict.set("Subtype", "Image");
                        sm.dict.set("Width", *w as i64);
                        sm.dict.set("Height", *h as i64);
                        sm.dict.set("BitsPerComponent", 8i64);
                        sm.dict.set("ColorSpace", "DeviceGray");
                        sm.dict.set("Filter", "FlateDecode");
                        sm.set_content(sm_bytes.clone());
                    }
                }
            }
            ReencodedPayload::JpegGray {
                w,
                h,
                jpeg,
                smask_flate,
            } => {
                if let Some(Object::Stream(s)) = doc.objects.get_mut(&cand.obj_id) {
                    s.dict.remove(b"DecodeParms");
                    s.dict.remove(b"Decode");
                    if cand.smask_opaque {
                        s.dict.remove(b"SMask");
                    }
                    s.dict.set("Type", "XObject");
                    s.dict.set("Subtype", "Image");
                    s.dict.set("Width", *w as i64);
                    s.dict.set("Height", *h as i64);
                    s.dict.set("BitsPerComponent", 8i64);
                    s.dict.set("ColorSpace", "DeviceGray");
                    s.dict.set("Filter", "DCTDecode");
                    s.set_content(jpeg.clone());
                }
                if let (Some(sid), Some(sm_bytes)) = (cand.smask_id, smask_flate) {
                    if let Some(Object::Stream(sm)) = doc.objects.get_mut(&sid) {
                        sm.dict.remove(b"DecodeParms");
                        sm.dict.remove(b"Decode");
                        sm.dict.set("Type", "XObject");
                        sm.dict.set("Subtype", "Image");
                        sm.dict.set("Width", *w as i64);
                        sm.dict.set("Height", *h as i64);
                        sm.dict.set("BitsPerComponent", 8i64);
                        sm.dict.set("ColorSpace", "DeviceGray");
                        sm.dict.set("Filter", "FlateDecode");
                        sm.set_content(sm_bytes.clone());
                    }
                }
            }
            ReencodedPayload::CcittG4 { w, h, g4 } => {
                if let Some(Object::Stream(s)) = doc.objects.get_mut(&cand.obj_id) {
                    s.dict.remove(b"Decode");
                    s.dict.remove(b"SMask");
                    s.dict.set("Type", "XObject");
                    s.dict.set("Subtype", "Image");
                    s.dict.set("Width", *w as i64);
                    s.dict.set("Height", *h as i64);
                    s.dict.set("BitsPerComponent", 1i64);
                    s.dict.set("ColorSpace", "DeviceGray");
                    s.dict.set("Filter", "CCITTFaxDecode");
                    let mut dp = Dictionary::new();
                    dp.set("K", -1i64);
                    dp.set("Columns", *w as i64);
                    dp.set("Rows", *h as i64);
                    dp.set("EndOfBlock", true);
                    dp.set("BlackIs1", false);
                    s.dict.set("DecodeParms", Object::Dictionary(dp));
                    s.set_content(g4.clone());
                }
            }
        }
    }
    doc.prune_objects();
    serialize_lopdf_doc(&mut doc)
}

fn verify_pdf_readable(api: &PdfiumApi, bytes: &[u8], expected_pages: usize) -> bool {
    let Ok(doc) = OwnedDoc::from_bytes(api, bytes.to_vec(), None) else {
        return false;
    };
    let count = doc.page_count();
    if count == 0 || count != expected_pages {
        return false;
    }
    if OwnedPage::load(api, doc.doc, 0).is_err() {
        return false;
    }
    if count > 1 && OwnedPage::load(api, doc.doc, count - 1).is_err() {
        return false;
    }
    true
}

fn preset_params(preset: CompressPreset) -> (f32, u8) {
    match preset {
        CompressPreset::High => (220.0, 84),
        CompressPreset::Balanced => (150.0, 74),
        CompressPreset::Strong => (100.0, 58),
    }
}

pub fn downsample_images_in_doc(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    preset: CompressPreset,
) -> PdfResult<()> {
    let (target_dpi, jpeg_q) = preset_params(preset);
    let total = doc.page_count();

    for p_idx in 0..total {
        let mut page = OwnedPage::load(api, doc.doc, p_idx)?;
        let obj_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
        let mut modified = false;

        for oi in 0..obj_count {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, oi as c_int) };
            if obj.is_null() {
                continue;
            }
            if unsafe { (api.fpdf_page_obj_get_type)(obj) } != FPDF_PAGEOBJ_IMAGE {
                continue;
            }

            let mut px_w = 0u32;
            let mut px_h = 0u32;
            if unsafe { (api.fpdf_image_obj_get_image_pixel_size)(obj, &mut px_w, &mut px_h) } == 0
                || px_w < 64
                || px_h < 64
            {
                continue;
            }

            let mut l = 0.0f32;
            let mut b = 0.0f32;
            let mut r = 0.0f32;
            let mut t = 0.0f32;
            if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } == 0
            {
                continue;
            }
            let disp_w_in = ((r - l).abs() / 72.0).max(0.05);
            let disp_h_in = ((t - b).abs() / 72.0).max(0.05);
            let eff_dpi = (px_w as f32 / disp_w_in).max(px_h as f32 / disp_h_in);
            if eff_dpi <= target_dpi * 1.15 {
                continue;
            }

            let bmp = unsafe { (api.fpdf_image_obj_get_bitmap)(obj) };
            if bmp.is_null() {
                continue;
            }
            let fmt = unsafe { (api.fpdf_bitmap_get_format)(bmp) };
            let bw = unsafe { (api.fpdf_bitmap_get_width)(bmp) } as u32;
            let bh = unsafe { (api.fpdf_bitmap_get_height)(bmp) } as u32;
            let stride = unsafe { (api.fpdf_bitmap_get_stride)(bmp) } as usize;
            let buf_ptr = unsafe { (api.fpdf_bitmap_get_buffer)(bmp) } as *const u8;

            if buf_ptr.is_null() || bw == 0 || bh == 0 || (fmt != 2 && fmt != 3 && fmt != 4) {
                unsafe { (api.fpdf_bitmap_destroy)(bmp) };
                continue;
            }

            let bpp = if fmt == 3 { 3usize } else { 4usize };
            let mut has_alpha = false;
            let mut rgb = Vec::with_capacity((bw * bh * 3) as usize);

            unsafe {
                for y in 0..bh as usize {
                    let row = std::slice::from_raw_parts(buf_ptr.add(y * stride), bw as usize * bpp);
                    for px in row.chunks_exact(bpp) {
                        if fmt == 4 && px[3] < 250 {
                            has_alpha = true;
                            break;
                        }
                        rgb.push(px[2]);
                        rgb.push(px[1]);
                        rgb.push(px[0]);
                    }
                    if has_alpha {
                        break;
                    }
                }
                (api.fpdf_bitmap_destroy)(bmp);
            }

            if has_alpha {
                continue;
            }

            let scale = (target_dpi / eff_dpi).clamp(0.15, 0.95);
            let nw = ((bw as f32) * scale).round().max(32.0) as u32;
            let nh = ((bh as f32) * scale).round().max(32.0) as u32;

            let Some(img_buf) = ImageBuffer::<Rgb<u8>, Vec<u8>>::from_raw(bw, bh, rgb) else {
                continue;
            };
            let resized = image::imageops::resize(&img_buf, nw, nh, FilterType::CatmullRom);
            let mut bgra_tmp = Vec::with_capacity((nw * nh * 4) as usize);
            for p in resized.pixels() {
                bgra_tmp.push(p.0[2]);
                bgra_tmp.push(p.0[1]);
                bgra_tmp.push(p.0[0]);
                bgra_tmp.push(255);
            }
            let Ok(jpg_bytes) = encode_bgra_to_jpeg_moz(nw, nh, &bgra_tmp, jpeg_q) else {
                continue;
            };

            let mut mat = crate::pdfium_ffi::FsMatrix {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 0.0,
                f: 0.0,
            };
            let has_mat = unsafe { (api.fpdf_page_obj_get_matrix)(obj, &mut mat) } != 0;

            let mut ma = MemAccess { data: &jpg_bytes };
            let mut fa = FpdfFileAccess {
                file_len: jpg_bytes.len() as c_ulong,
                get_block: mem_get_block,
                param: (&mut ma as *mut MemAccess<'_>) as *mut c_void,
            };
            let mut page_ptr: FpdfPage = page.page;
            let ok = unsafe {
                (api.fpdf_image_obj_load_jpeg_file_inline)(&mut page_ptr, 1, obj, &mut fa)
            };
            if ok != 0 {
                if has_mat {
                    unsafe { (api.fpdf_page_obj_set_matrix)(obj, &mat) };
                }
                modified = true;
            }
        }

        if modified {
            unsafe { (api.fpdf_page_generate_content)(page.page) };
        }
        let _ = &mut page;
    }

    Ok(())
}

fn pdfium_fallback_compress(
    api: &PdfiumApi,
    clean_pdf_bytes: &[u8],
    preset: CompressPreset,
) -> PdfResult<Vec<u8>> {
    let stage1 = {
        let doc = OwnedDoc::from_bytes(api, clean_pdf_bytes.to_vec(), None)?;
        downsample_images_in_doc(api, &doc, preset)?;
        doc.save_to_bytes()?
    };
    let stage2 = lopdf_structural_compress(&stage1).unwrap_or_else(|_| stage1.clone());
    if OwnedDoc::from_bytes(api, stage2.clone(), None).is_ok() && stage2.len() <= stage1.len() {
        Ok(stage2)
    } else {
        Ok(stage1)
    }
}

/// Compute internal byte ceiling strictly under the user-requested `< X` threshold.
/// Targeting ~94.5% guarantees compressed files fit comfortably below both binary
/// (1024-based KB/MB) and decimal (1000-based KB/MB) web portal limits.
fn strict_under_ceiling(target_bytes: usize) -> usize {
    let raw = target_bytes.max(1024);
    let pct_cap = ((raw as u128) * 945 / 1000) as usize;
    let min_gap = (raw / 25).clamp(1024, 65536);
    pct_cap.min(raw.saturating_sub(min_gap)).max(1024)
}

pub fn compress_pdf_bytes<F>(
    api: &PdfiumApi,
    clean_pdf_bytes: &[u8],
    req: &CompressPdfReq,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> PdfResult<CompressBytesOutput>
where
    F: FnMut(CompressProgress),
{
    check_cancelled(cancel)?;
    let orig_doc = OwnedDoc::from_bytes(api, clean_pdf_bytes.to_vec(), None)?;
    let expected_pages = orig_doc.page_count();
    drop(orig_doc);

    let (user_target_bytes, solve_ceiling_bytes) = match &req.mode {
        CompressMode::Preset { .. } => (None, None),
        CompressMode::TargetSize { target_bytes, .. } => {
            let user_tgt = (*target_bytes).max(1024);
            (Some(user_tgt), Some(strict_under_ceiling(user_tgt)))
        }
    };

    on_progress(CompressProgress {
        stage: "lossless".to_string(),
        percent: 10,
        current_bytes: clean_pdf_bytes.len(),
        target_bytes: user_target_bytes,
        iteration: 0,
        max_iterations: if user_target_bytes.is_some() { 7 } else { 1 },
    });

    let mut base_doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf compress load_mem failed: {e}")))?;

    let (duplicates_removed, junk_bytes_removed) = lossless_optimize_doc(
        &mut base_doc,
        req.strip_metadata_junk,
        req.deduplicate_streams,
        false,
    );
    let lossless_bytes = serialize_lopdf_doc(&mut base_doc)?;
    let lossless_valid = verify_pdf_readable(api, &lossless_bytes, expected_pages);
    let best_lossless = if lossless_valid && lossless_bytes.len() <= clean_pdf_bytes.len() {
        lossless_bytes.clone()
    } else {
        clean_pdf_bytes.to_vec()
    };

    check_cancelled(cancel)?;

    // Early return if strictly under target ceiling by pure lossless optimization
    if let (Some(user_target), Some(solve_ceiling)) = (user_target_bytes, solve_ceiling_bytes) {
        if best_lossless.len() <= solve_ceiling {
            on_progress(CompressProgress {
                stage: "done".to_string(),
                percent: 100,
                current_bytes: best_lossless.len(),
                target_bytes: Some(user_target),
                iteration: 0,
                max_iterations: 7,
            });
            return Ok(CompressBytesOutput {
                bytes: best_lossless,
                target_bytes: Some(user_target),
                target_met: true,
                effective_dpi: None,
                effective_quality: None,
                images_optimized: 0,
                duplicates_removed,
                junk_bytes_removed,
                iterations: 0,
                strategy_note: "lossless_sufficient".to_string(),
            });
        }
    }

    on_progress(CompressProgress {
        stage: "analyzing_images".to_string(),
        percent: 25,
        current_bytes: best_lossless.len(),
        target_bytes: user_target_bytes,
        iteration: 0,
        max_iterations: if user_target_bytes.is_some() { 7 } else { 1 },
    });

    let candidates = extract_image_candidates(&base_doc);
    check_cancelled(cancel)?;

    match req.mode {
        CompressMode::Preset { preset } => {
            if candidates.is_empty() {
                let fb = pdfium_fallback_compress(api, clean_pdf_bytes, preset)
                    .unwrap_or_else(|_| best_lossless.clone());
                let chosen = if verify_pdf_readable(api, &fb, expected_pages)
                    && fb.len() < best_lossless.len()
                {
                    fb
                } else {
                    best_lossless.clone()
                };
                let (dpi, q) = preset_params(preset);
                on_progress(CompressProgress {
                    stage: "done".to_string(),
                    percent: 100,
                    current_bytes: chosen.len(),
                    target_bytes: None,
                    iteration: 1,
                    max_iterations: 1,
                });
                return Ok(CompressBytesOutput {
                    bytes: chosen,
                    target_bytes: None,
                    target_met: true,
                    effective_dpi: Some(dpi as u32),
                    effective_quality: Some(q),
                    images_optimized: 0,
                    duplicates_removed,
                    junk_bytes_removed,
                    iterations: 1,
                    strategy_note: "preset_pdfium_fallback".to_string(),
                });
            }

            let t = match preset {
                CompressPreset::High => 0.84,
                CompressPreset::Balanced => 0.56,
                CompressPreset::Strong => 0.28,
            };
            let allow_bilevel = matches!(preset, CompressPreset::Strong);
            let outcome = evaluate_candidates_at_t(&candidates, t, false, allow_bilevel, false);
            let assembled = apply_payloads_to_doc(&base_doc, &candidates, &outcome.payloads)?;
            let chosen = if verify_pdf_readable(api, &assembled, expected_pages)
                && assembled.len() < best_lossless.len()
            {
                assembled
            } else {
                best_lossless
            };
            let (dpi, q) = ladder_params(t);
            on_progress(CompressProgress {
                stage: "done".to_string(),
                percent: 100,
                current_bytes: chosen.len(),
                target_bytes: None,
                iteration: 1,
                max_iterations: 1,
            });
            Ok(CompressBytesOutput {
                bytes: chosen,
                target_bytes: None,
                target_met: true,
                effective_dpi: Some(dpi.round() as u32),
                effective_quality: Some(q),
                images_optimized: outcome.optimized_count,
                duplicates_removed,
                junk_bytes_removed,
                iterations: 1,
                strategy_note: "preset_mozjpeg".to_string(),
            })
        }

        CompressMode::TargetSize {
            target_bytes: raw_target,
            allow_grayscale,
            allow_bilevel_scans,
            use_zopfli,
        } => {
            let user_target = raw_target.max(1024);
            let solve_ceiling = strict_under_ceiling(user_target);

            // Optional Zopfli squeeze on non-image streams when lossless wasn't enough
            let mut zopfli_doc_opt: Option<(Document, Vec<u8>)> = None;
            let mut current_doc = base_doc.clone();
            let mut current_base_bytes = lossless_bytes.clone();

            if use_zopfli {
                let mut zdoc = base_doc.clone();
                let _ = lossless_optimize_doc(&mut zdoc, false, false, true);
                if let Ok(zbytes) = serialize_lopdf_doc(&mut zdoc) {
                    if verify_pdf_readable(api, &zbytes, expected_pages)
                        && zbytes.len() < current_base_bytes.len()
                    {
                        current_doc = zdoc.clone();
                        current_base_bytes = zbytes.clone();
                        zopfli_doc_opt = Some((zdoc, zbytes));
                        if current_base_bytes.len() <= solve_ceiling {
                            on_progress(CompressProgress {
                                stage: "done".to_string(),
                                percent: 100,
                                current_bytes: current_base_bytes.len(),
                                target_bytes: Some(user_target),
                                iteration: 1,
                                max_iterations: 7,
                            });
                            return Ok(CompressBytesOutput {
                                bytes: current_base_bytes,
                                target_bytes: Some(user_target),
                                target_met: true,
                                effective_dpi: None,
                                effective_quality: None,
                                images_optimized: 0,
                                duplicates_removed,
                                junk_bytes_removed,
                                iterations: 1,
                                strategy_note: "zopfli_lossless_sufficient".to_string(),
                            });
                        }
                    }
                }
            }
            let _ = zopfli_doc_opt;

            if candidates.is_empty() {
                // Fallback to PDFium path in case document only contains CMYK/JPX images
                let fb = pdfium_fallback_compress(api, clean_pdf_bytes, CompressPreset::Strong)
                    .unwrap_or_else(|_| current_base_bytes.clone());
                let chosen = if verify_pdf_readable(api, &fb, expected_pages)
                    && fb.len() < current_base_bytes.len()
                {
                    fb
                } else {
                    current_base_bytes
                };
                let met = chosen.len() < user_target;
                on_progress(CompressProgress {
                    stage: "done".to_string(),
                    percent: 100,
                    current_bytes: chosen.len(),
                    target_bytes: Some(user_target),
                    iteration: 1,
                    max_iterations: 7,
                });
                return Ok(CompressBytesOutput {
                    bytes: chosen,
                    target_bytes: Some(user_target),
                    target_met: met,
                    effective_dpi: None,
                    effective_quality: None,
                    images_optimized: 0,
                    duplicates_removed,
                    junk_bytes_removed,
                    iterations: 1,
                    strategy_note: if met {
                        "fallback_target_met".to_string()
                    } else {
                        "no_optimizable_images".to_string()
                    },
                });
            }

            let orig_cand_img_bytes: usize = candidates
                .iter()
                .map(|c| c.orig_bytes.saturating_add(c.smask_orig_bytes))
                .sum();
            let fixed_bytes = current_base_bytes.len().saturating_sub(orig_cand_img_bytes);
            let margin = (solve_ceiling / 100).clamp(2048, 32768);
            let mut img_budget = solve_ceiling.saturating_sub(fixed_bytes.saturating_add(margin));

            // Check minimum achievable floor at t = 0.0
            check_cancelled(cancel)?;
            let floor_outcome =
                evaluate_candidates_at_t(&candidates, 0.0, allow_grayscale, allow_bilevel_scans, use_zopfli);
            if img_budget == 0 || floor_outcome.total_img_bytes > img_budget {
                let assembled_floor =
                    apply_payloads_to_doc(&current_doc, &candidates, &floor_outcome.payloads)?;
                let chosen = if verify_pdf_readable(api, &assembled_floor, expected_pages)
                    && assembled_floor.len() < current_base_bytes.len()
                {
                    assembled_floor
                } else {
                    current_base_bytes
                };
                let met = chosen.len() < user_target;
                let (dpi, q) = ladder_params(0.0);
                on_progress(CompressProgress {
                    stage: "done".to_string(),
                    percent: 100,
                    current_bytes: chosen.len(),
                    target_bytes: Some(user_target),
                    iteration: 1,
                    max_iterations: 7,
                });
                return Ok(CompressBytesOutput {
                    bytes: chosen,
                    target_bytes: Some(user_target),
                    target_met: met,
                    effective_dpi: Some(dpi.round() as u32),
                    effective_quality: Some(q),
                    images_optimized: floor_outcome.optimized_count,
                    duplicates_removed,
                    junk_bytes_removed,
                    iterations: 1,
                    strategy_note: if met {
                        "target_met_at_floor".to_string()
                    } else {
                        "below_minimum_floor".to_string()
                    },
                });
            }

            // Hybrid Binary + Log-Secant search over t in [0.0, 1.0]
            let mut lo = 0.0f32;
            let mut lo_size = floor_outcome.total_img_bytes;
            let mut hi = 1.0f32;

            check_cancelled(cancel)?;
            let ceil_outcome =
                evaluate_candidates_at_t(&candidates, 1.0, allow_grayscale, allow_bilevel_scans, use_zopfli);
            let mut hi_size = ceil_outcome.total_img_bytes;

            let mut best_t = 0.0f32;
            let mut best_outcome = floor_outcome;
            let mut iterations = 1usize;

            if hi_size <= img_budget {
                best_t = 1.0;
                best_outcome = ceil_outcome;
            } else {
                let max_iters = 7usize;
                for iter in 1..=max_iters {
                    check_cancelled(cancel)?;
                    iterations = iter;

                    let t_mid = if hi_size > lo_size && img_budget > lo_size && hi_size > img_budget
                    {
                        let lo_log = (lo_size.max(1) as f64).ln();
                        let hi_log = (hi_size.max(1) as f64).ln();
                        let tgt_log = (img_budget.max(1) as f64).ln();
                        let frac = ((tgt_log - lo_log) / (hi_log - lo_log)).clamp(0.15, 0.85) as f32;
                        let secant = lo + (hi - lo) * frac;
                        let bisection = 0.5 * (lo + hi);
                        // Blend secant and bisection for fast + guaranteed convergence
                        0.6 * secant + 0.4 * bisection
                    } else {
                        0.5 * (lo + hi)
                    };

                    let outcome = evaluate_candidates_at_t(
                        &candidates,
                        t_mid,
                        allow_grayscale,
                        allow_bilevel_scans,
                        use_zopfli,
                    );
                    let est_total = fixed_bytes.saturating_add(outcome.total_img_bytes);
                    on_progress(CompressProgress {
                        stage: "searching".to_string(),
                        percent: (30 + (iter * 55 / max_iters)).min(85) as u8,
                        current_bytes: est_total,
                        target_bytes: Some(user_target),
                        iteration: iter,
                        max_iterations: max_iters,
                    });

                    if outcome.total_img_bytes <= img_budget {
                        lo = t_mid;
                        lo_size = outcome.total_img_bytes;
                        let reached_96_pct =
                            outcome.total_img_bytes.saturating_mul(100) >= img_budget.saturating_mul(96);
                        if t_mid >= best_t {
                            best_t = t_mid;
                            best_outcome = outcome;
                        }
                        if reached_96_pct {
                            break;
                        }
                    } else {
                        hi = t_mid;
                        hi_size = outcome.total_img_bytes;
                    }

                    if (hi - lo) < 0.025 {
                        break;
                    }
                }
            }

            on_progress(CompressProgress {
                stage: "assembling".to_string(),
                percent: 90,
                current_bytes: fixed_bytes.saturating_add(best_outcome.total_img_bytes),
                target_bytes: Some(user_target),
                iteration: iterations,
                max_iterations: 7,
            });

            let mut chosen_bytes =
                apply_payloads_to_doc(&current_doc, &candidates, &best_outcome.payloads)?;

            // 1-2 calibration shots if serialization overhead pushed actual bytes over solve_ceiling
            for _calib in 0..2 {
                if chosen_bytes.len() <= solve_ceiling || best_t <= 0.0 {
                    break;
                }
                check_cancelled(cancel)?;
                let overshoot = chosen_bytes.len() - solve_ceiling;
                img_budget = best_outcome
                    .total_img_bytes
                    .saturating_sub(overshoot.saturating_add(2048));
                let mut cal_lo = 0.0f32;
                let mut cal_hi = best_t;
                let mut cal_best_t = 0.0f32;
                let mut cal_best_outcome = evaluate_candidates_at_t(
                    &candidates,
                    0.0,
                    allow_grayscale,
                    allow_bilevel_scans,
                    use_zopfli,
                );
                if cal_best_outcome.total_img_bytes <= img_budget {
                    for _ in 0..4 {
                        let mid = 0.5 * (cal_lo + cal_hi);
                        let tr = evaluate_candidates_at_t(
                            &candidates,
                            mid,
                            allow_grayscale,
                            allow_bilevel_scans,
                            use_zopfli,
                        );
                        if tr.total_img_bytes <= img_budget {
                            cal_lo = mid;
                            if mid >= cal_best_t {
                                cal_best_t = mid;
                                cal_best_outcome = tr;
                            }
                        } else {
                            cal_hi = mid;
                        }
                        if (cal_hi - cal_lo) < 0.02 {
                            break;
                        }
                    }
                }
                let next_bytes =
                    apply_payloads_to_doc(&current_doc, &candidates, &cal_best_outcome.payloads)?;
                if next_bytes.len() < chosen_bytes.len() {
                    chosen_bytes = next_bytes;
                    best_t = cal_best_t;
                    best_outcome = cal_best_outcome;
                } else {
                    break;
                }
            }

            let final_bytes = if verify_pdf_readable(api, &chosen_bytes, expected_pages)
                && chosen_bytes.len() <= clean_pdf_bytes.len()
            {
                chosen_bytes
            } else if verify_pdf_readable(api, &current_base_bytes, expected_pages)
                && current_base_bytes.len() <= clean_pdf_bytes.len()
            {
                current_base_bytes
            } else {
                best_lossless
            };

            let target_met = final_bytes.len() < user_target;
            let (dpi, q) = ladder_params(best_t);

            on_progress(CompressProgress {
                stage: "done".to_string(),
                percent: 100,
                current_bytes: final_bytes.len(),
                target_bytes: Some(user_target),
                iteration: iterations,
                max_iterations: 7,
            });

            Ok(CompressBytesOutput {
                bytes: final_bytes,
                target_bytes: Some(user_target),
                target_met,
                effective_dpi: Some(dpi.round() as u32),
                effective_quality: Some(q),
                images_optimized: best_outcome.optimized_count,
                duplicates_removed,
                junk_bytes_removed,
                iterations,
                strategy_note: if target_met {
                    "target_met".to_string()
                } else {
                    "below_minimum_floor".to_string()
                },
            })
        }
    }
}
