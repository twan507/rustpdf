//! End-to-end photo-to-scan pipeline: quad detection, rectification, rotation, lighting
//! flattening, scan cleanup, display/preview rendering, and multi-page PDF assembly.

use crate::compress::{encode_jpeg_moz, serialize_lopdf_doc};
use crate::image_decode;
use crate::photo_light;
use crate::photo_rectify::{self, PageQuad};
use crate::scan_clean::{self, CleanedPage};
use crate::types::{PdfError, PdfResult, ScanCleanOptions};
use image::{RgbImage, RgbaImage};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

pub const MAX_PHOTO_CACHE_ENTRIES: usize = 2;
pub const MAX_PHOTO_CACHE_BYTES: usize = 96 * 1024 * 1024;
const PHOTO_STYLE_JPEG_QUALITY: u8 = 88;
const DISPLAY_JPEG_QUALITY: u8 = 85;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhotoScanInfo {
    pub width_px: u32,
    pub height_px: u32,
    pub quad: PageQuad,
    pub confident: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhotoPageStyle {
    Scan,
    Photo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoScanItem {
    pub path: String,
    pub quad: PageQuad,
    #[serde(default)]
    pub rotate_quarter: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoScanOptions {
    pub style: PhotoPageStyle,
    pub keep_color: bool,
    pub text_weight: i32,
}

impl Default for PhotoScanOptions {
    fn default() -> Self {
        Self {
            style: PhotoPageStyle::Scan,
            keep_color: true,
            text_weight: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoScanProgress {
    pub done: usize,
    pub total: usize,
    pub page_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PhotoFileKey {
    path: String,
    len: u64,
    modified: Option<SystemTime>,
}

pub(crate) struct DecodedPhoto {
    pub image: RgbImage,
    #[cfg(test)]
    _tracker: Option<DecodeLiveGuard>,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct DecodeObserver {
    live: std::sync::atomic::AtomicUsize,
    peak: std::sync::atomic::AtomicUsize,
    total: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl DecodeObserver {
    fn track(self: &Arc<Self>) -> DecodeLiveGuard {
        self.total.fetch_add(1, Ordering::SeqCst);
        let cur = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        let mut peak = self.peak.load(Ordering::SeqCst);
        while cur > peak {
            match self.peak.compare_exchange_weak(
                peak,
                cur,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(p) => peak = p,
            }
        }
        DecodeLiveGuard(Arc::clone(self))
    }

    pub(crate) fn stats(&self) -> (usize, usize, usize) {
        (
            self.live.load(Ordering::SeqCst),
            self.peak.load(Ordering::SeqCst),
            self.total.load(Ordering::SeqCst),
        )
    }
}

#[cfg(test)]
struct DecodeLiveGuard(Arc<DecodeObserver>);

#[cfg(test)]
impl Drop for DecodeLiveGuard {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
    }
}

struct CachedPhotoEntry {
    key: PhotoFileKey,
    photo: Arc<DecodedPhoto>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct PhotoDecodeCache {
    entries: VecDeque<CachedPhotoEntry>,
    total_bytes: usize,
    generation: u64,
    #[cfg(test)]
    observer: Arc<DecodeObserver>,
}

impl PhotoDecodeCache {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
        self.generation = self.generation.wrapping_add(1);
    }

    fn insert_if_generation(
        &mut self,
        expected_generation: u64,
        key: PhotoFileKey,
        photo: Arc<DecodedPhoto>,
        bytes: usize,
    ) {
        if self.generation != expected_generation {
            return;
        }
        self.insert(key, photo, bytes);
    }

    fn get(&mut self, key: &PhotoFileKey) -> Option<Arc<DecodedPhoto>> {
        let pos = self.entries.iter().position(|e| &e.key == key)?;
        if pos + 1 != self.entries.len() {
            if let Some(entry) = self.entries.remove(pos) {
                self.entries.push_back(entry);
            }
        }
        self.entries.back().map(|e| Arc::clone(&e.photo))
    }

    fn evict_to_max(&mut self, max_entries: usize) {
        while self.entries.len() > max_entries {
            if let Some(old) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            }
        }
    }

    fn insert(&mut self, key: PhotoFileKey, photo: Arc<DecodedPhoto>, bytes: usize) {
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            }
        }
        if bytes > MAX_PHOTO_CACHE_BYTES {
            return;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_PHOTO_CACHE_ENTRIES
                || self.total_bytes.saturating_add(bytes) > MAX_PHOTO_CACHE_BYTES)
        {
            if let Some(old) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.push_back(CachedPhotoEntry { key, photo, bytes });
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, usize) {
        (self.entries.len(), self.total_bytes)
    }

    #[cfg(test)]
    pub(crate) fn observer_stats(&self) -> (usize, usize, usize) {
        self.observer.stats()
    }
}

fn file_display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

fn photo_error(path: &str, detail: impl std::fmt::Display) -> PdfError {
    PdfError::Other(format!("{}: {detail}", file_display_name(path)))
}

fn file_key(path: &str) -> PdfResult<PhotoFileKey> {
    let meta = std::fs::metadata(path).map_err(|e| photo_error(path, e))?;
    if !meta.is_file() {
        return Err(photo_error(path, "not a regular file"));
    }
    Ok(PhotoFileKey {
        path: path.to_string(),
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn rgba_to_rgb_on_white(rgba: &RgbaImage) -> RgbImage {
    let (w, h) = rgba.dimensions();
    let src = rgba.as_raw();
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in src.as_chunks::<4>().0 {
        let a = px[3] as u32;
        if a == 255 {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        } else if a == 0 {
            rgb.push(255);
            rgb.push(255);
            rgb.push(255);
        } else {
            let inv = 255 - a;
            rgb.push(((px[0] as u32 * a + 255 * inv + 127) / 255) as u8);
            rgb.push(((px[1] as u32 * a + 255 * inv + 127) / 255) as u8);
            rgb.push(((px[2] as u32 * a + 255 * inv + 127) / 255) as u8);
        }
    }
    RgbImage::from_raw(w, h, rgb).expect("RGB buffer length matches RGBA dimensions")
}

fn decode_photo_direct(
    path: &str,
    #[cfg(test)] observer: Option<&Arc<DecodeObserver>>,
) -> PdfResult<DecodedPhoto> {
    let raw_bytes = std::fs::read(path).map_err(|e| photo_error(path, e))?;
    let rgba = image_decode::decode_image_to_rgba(&raw_bytes).map_err(|e| photo_error(path, e))?;
    drop(raw_bytes);
    if rgba.width() == 0 || rgba.height() == 0 {
        return Err(photo_error(path, "image has zero width or height"));
    }
    let image = rgba_to_rgb_on_white(&rgba);
    drop(rgba);
    Ok(DecodedPhoto {
        image,
        #[cfg(test)]
        _tracker: observer.map(|o| o.track()),
    })
}

fn get_or_decode_photo(
    cache: &Mutex<PhotoDecodeCache>,
    path: &str,
    store_in_cache: bool,
) -> PdfResult<Arc<DecodedPhoto>> {
    get_or_decode_photo_with_hook(cache, path, store_in_cache, || {})
}

fn get_or_decode_photo_with_hook<F>(
    cache: &Mutex<PhotoDecodeCache>,
    path: &str,
    store_in_cache: bool,
    on_decoded_before_insert: F,
) -> PdfResult<Arc<DecodedPhoto>>
where
    F: FnOnce(),
{
    let key = file_key(path)?;
    #[cfg(test)]
    let (gen_before, observer) = {
        let mut guard = cache.lock().unwrap();
        if let Some(hit) = guard.get(&key) {
            return Ok(hit);
        }
        guard.evict_to_max(MAX_PHOTO_CACHE_ENTRIES.saturating_sub(1));
        (guard.generation, Arc::clone(&guard.observer))
    };
    #[cfg(not(test))]
    let gen_before = {
        let mut guard = cache.lock().unwrap();
        if let Some(hit) = guard.get(&key) {
            return Ok(hit);
        }
        guard.evict_to_max(MAX_PHOTO_CACHE_ENTRIES.saturating_sub(1));
        guard.generation
    };

    #[cfg(test)]
    let decoded = Arc::new(decode_photo_direct(path, Some(&observer))?);
    #[cfg(not(test))]
    let decoded = Arc::new(decode_photo_direct(path)?);
    on_decoded_before_insert();
    if store_in_cache {
        let bytes = decoded.image.as_raw().len();
        let mut guard = cache.lock().unwrap();
        guard.insert_if_generation(gen_before, key, Arc::clone(&decoded), bytes);
    }
    Ok(decoded)
}

fn downscale_rgb_max_side(img: RgbImage, max_side: u32) -> RgbImage {
    if max_side == 0 {
        return img;
    }
    let (w, h) = img.dimensions();
    let long_side = w.max(h);
    if long_side <= max_side {
        return img;
    }
    let scale = max_side as f64 / long_side as f64;
    let nw = ((w as f64 * scale).round() as u32).max(1);
    let nh = ((h as f64 * scale).round() as u32).max(1);
    image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
}

fn encode_png_rgb(img: &RgbImage) -> PdfResult<Vec<u8>> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    img.write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| PdfError::Other(format!("PNG encode failed: {e}")))?;
    Ok(cursor.into_inner())
}

fn check_cancelled(cancel: &AtomicBool) -> PdfResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(PdfError::Other("cancelled".into()))
    } else {
        Ok(())
    }
}

enum ProcessedPhotoPage {
    Scan {
        cleaned: CleanedPage,
        width_pt: f32,
        height_pt: f32,
    },
    Photo {
        image: RgbImage,
        width_pt: f32,
        height_pt: f32,
    },
}

/// Shared single-page processing pipeline used by both preview and final PDF generation.
fn process_photo_page(
    src: &RgbImage,
    item: &PhotoScanItem,
    opts: &PhotoScanOptions,
    page_index: usize,
    cancel: &AtomicBool,
) -> PdfResult<ProcessedPhotoPage> {
    check_cancelled(cancel)?;
    if !photo_rectify::is_valid_quad(&item.quad) {
        return Err(photo_error(&item.path, "invalid page corners"));
    }

    let rectified =
        photo_rectify::rectify_page(src, &item.quad).map_err(|e| photo_error(&item.path, e))?;
    check_cancelled(cancel)?;

    let turns = item.rotate_quarter.rem_euclid(4) as u32;
    let mut image = match turns {
        1 => image::imageops::rotate90(&rectified.image),
        2 => image::imageops::rotate180(&rectified.image),
        3 => image::imageops::rotate270(&rectified.image),
        _ => rectified.image,
    };
    let (width_pt, height_pt) = if turns % 2 == 1 {
        (rectified.height_pt, rectified.width_pt)
    } else {
        (rectified.width_pt, rectified.height_pt)
    };
    let dpi = rectified.dpi;
    check_cancelled(cancel)?;

    match opts.style {
        PhotoPageStyle::Scan => {
            photo_light::flatten_photo_light(&mut image, dpi);
            check_cancelled(cancel)?;
            let sc_opts = ScanCleanOptions {
                pages: None,
                straighten: true,
                despeckle: true,
                remove_borders: true,
                keep_color: opts.keep_color,
                text_weight: opts.text_weight.clamp(-2, 2),
            };
            let cleaned = scan_clean::clean_page_with_overlays_cancel(
                image, dpi, page_index, &sc_opts, false, cancel,
            );
            check_cancelled(cancel)?;
            Ok(ProcessedPhotoPage::Scan {
                cleaned,
                width_pt,
                height_pt,
            })
        }
        PhotoPageStyle::Photo => Ok(ProcessedPhotoPage::Photo {
            image,
            width_pt,
            height_pt,
        }),
    }
}

/// Returns `Scan yyyy-mm-dd.pdf` using the machine's local date.
pub fn local_scan_pdf_name() -> String {
    let (y, m, d) = local_ymd();
    format!("Scan {y:04}-{m:02}-{d:02}.pdf")
}

#[cfg(windows)]
fn local_ymd() -> (u16, u16, u16) {
    #[repr(C)]
    #[derive(Default)]
    struct WinSystemTime {
        w_year: u16,
        w_month: u16,
        w_day_of_week: u16,
        w_day: u16,
        w_hour: u16,
        w_minute: u16,
        w_second: u16,
        w_milliseconds: u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut WinSystemTime);
    }

    let mut st = WinSystemTime::default();
    unsafe { GetLocalTime(&mut st) };
    (st.w_year, st.w_month, st.w_day)
}

#[cfg(not(windows))]
fn local_ymd() -> (u16, u16, u16) {
    let secs = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Howard Hinnant's civil-from-days algorithm (UTC fallback on non-Windows).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year as u16, m as u16, d as u16)
}

pub fn analyze_photo(path: &str) -> PdfResult<PhotoScanInfo> {
    #[cfg(test)]
    let decoded = decode_photo_direct(path, None)?;
    #[cfg(not(test))]
    let decoded = decode_photo_direct(path)?;
    let (width_px, height_px) = decoded.image.dimensions();
    let det = photo_rectify::detect_page_quad(&decoded.image);
    Ok(PhotoScanInfo {
        width_px,
        height_px,
        quad: det.quad,
        confident: det.confident,
    })
}

pub(crate) fn analyze_photo_cached(
    cache: &Mutex<PhotoDecodeCache>,
    path: &str,
) -> PdfResult<PhotoScanInfo> {
    let decoded = get_or_decode_photo(cache, path, true)?;
    let (width_px, height_px) = decoded.image.dimensions();
    let det = photo_rectify::detect_page_quad(&decoded.image);
    Ok(PhotoScanInfo {
        width_px,
        height_px,
        quad: det.quad,
        confident: det.confident,
    })
}

pub fn photo_display_jpeg(path: &str, max_side: u32) -> PdfResult<Vec<u8>> {
    #[cfg(test)]
    let decoded = decode_photo_direct(path, None)?;
    #[cfg(not(test))]
    let decoded = decode_photo_direct(path)?;
    let resized = downscale_rgb_max_side(decoded.image, max_side);
    encode_jpeg_moz(
        resized.as_raw(),
        resized.width(),
        resized.height(),
        DISPLAY_JPEG_QUALITY,
        false,
    )
}

pub(crate) fn photo_display_jpeg_cached(
    cache: &Mutex<PhotoDecodeCache>,
    path: &str,
    max_side: u32,
) -> PdfResult<Vec<u8>> {
    let decoded = get_or_decode_photo(cache, path, true)?;
    let (w, h) = decoded.image.dimensions();
    let resized = if max_side > 0 && w.max(h) > max_side {
        let scale = max_side as f64 / w.max(h) as f64;
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        image::imageops::resize(&decoded.image, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        decoded.image.clone()
    };
    drop(decoded);
    encode_jpeg_moz(
        resized.as_raw(),
        resized.width(),
        resized.height(),
        DISPLAY_JPEG_QUALITY,
        false,
    )
}

pub fn preview_photo_scan(
    item: &PhotoScanItem,
    opts: &PhotoScanOptions,
    max_side: u32,
) -> PdfResult<Vec<u8>> {
    let cancel = AtomicBool::new(false);
    #[cfg(test)]
    let decoded = decode_photo_direct(&item.path, None)?;
    #[cfg(not(test))]
    let decoded = decode_photo_direct(&item.path)?;
    let processed = process_photo_page(&decoded.image, item, opts, 0, &cancel)?;
    drop(decoded);
    encode_preview_bytes(processed, max_side, &cancel)
}

pub(crate) fn preview_photo_scan_cached(
    cache: &Mutex<PhotoDecodeCache>,
    item: &PhotoScanItem,
    opts: &PhotoScanOptions,
    max_side: u32,
    cancel: &AtomicBool,
) -> PdfResult<Vec<u8>> {
    check_cancelled(cancel)?;
    let decoded = get_or_decode_photo(cache, &item.path, true)?;
    check_cancelled(cancel)?;
    let processed = process_photo_page(&decoded.image, item, opts, 0, cancel)?;
    drop(decoded);
    encode_preview_bytes(processed, max_side, cancel)
}

fn encode_preview_bytes(
    processed: ProcessedPhotoPage,
    max_side: u32,
    cancel: &AtomicBool,
) -> PdfResult<Vec<u8>> {
    check_cancelled(cancel)?;
    match processed {
        ProcessedPhotoPage::Scan { cleaned, .. } => {
            let comp = scan_clean::composite_for_display(&cleaned, 0);
            drop(cleaned);
            check_cancelled(cancel)?;
            let out = downscale_rgb_max_side(comp, max_side);
            check_cancelled(cancel)?;
            encode_png_rgb(&out)
        }
        ProcessedPhotoPage::Photo { image, .. } => {
            let out = downscale_rgb_max_side(image, max_side);
            check_cancelled(cancel)?;
            encode_jpeg_moz(
                out.as_raw(),
                out.width(),
                out.height(),
                PHOTO_STYLE_JPEG_QUALITY,
                false,
            )
        }
    }
}

pub(crate) fn build_photos_scan_pdf<F>(
    cache: &Mutex<PhotoDecodeCache>,
    items: &[PhotoScanItem],
    opts: &PhotoScanOptions,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> PdfResult<Vec<u8>>
where
    F: FnMut(PhotoScanProgress),
{
    if items.is_empty() {
        return Err(PdfError::Other("No photos to convert".into()));
    }
    check_cancelled(cancel)?;

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut page_ids = Vec::with_capacity(items.len());
    let total = items.len();

    for (idx, item) in items.iter().enumerate() {
        check_cancelled(cancel)?;
        on_progress(PhotoScanProgress {
            done: idx,
            total,
            page_index: idx,
        });

        let decoded = get_or_decode_photo(cache, &item.path, false)?;
        check_cancelled(cancel)?;
        let processed = process_photo_page(&decoded.image, item, opts, idx, cancel)?;
        drop(decoded);
        check_cancelled(cancel)?;

        let xobj_id = doc.new_object_id();
        let (width_pt, height_pt) = match processed {
            ProcessedPhotoPage::Scan {
                cleaned,
                width_pt,
                height_pt,
            } => {
                scan_clean::write_cleaned_page(&mut doc, xobj_id, &cleaned)?;
                (width_pt, height_pt)
            }
            ProcessedPhotoPage::Photo {
                image,
                width_pt,
                height_pt,
            } => {
                let (iw, ih) = image.dimensions();
                let jpg =
                    encode_jpeg_moz(image.as_raw(), iw, ih, PHOTO_STYLE_JPEG_QUALITY, false)?;
                drop(image);
                let mut d = Dictionary::new();
                d.set("Type", "XObject");
                d.set("Subtype", "Image");
                d.set("Width", iw as i64);
                d.set("Height", ih as i64);
                d.set("ColorSpace", "DeviceRGB");
                d.set("BitsPerComponent", 8i64);
                d.set("Filter", "DCTDecode");
                let mut st = Stream::new(d, jpg);
                st.allows_compression = false;
                doc.objects.insert(xobj_id, Object::Stream(st));
                (width_pt, height_pt)
            }
        };

        check_cancelled(cancel)?;

        let content_str = format!("q {width_pt:.4} 0 0 {height_pt:.4} 0 0 cm /Im0 Do Q");
        let content_id = doc.add_object(Stream::new(Dictionary::new(), content_str.into_bytes()));
        let mut xobjs = Dictionary::new();
        xobjs.set("Im0", Object::Reference(xobj_id));
        let mut resources = Dictionary::new();
        resources.set("XObject", Object::Dictionary(xobjs));

        let page_dict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), width_pt.into(), height_pt.into()],
            "Resources" => Object::Dictionary(resources),
            "Contents" => content_id,
        };
        let page_id = doc.add_object(page_dict);
        page_ids.push(Object::Reference(page_id));
    }

    check_cancelled(cancel)?;
    on_progress(PhotoScanProgress {
        done: total,
        total,
        page_index: total - 1,
    });

    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => page_ids,
        "Count" => total as i64,
    };
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.prune_objects();
    serialize_lopdf_doc(&mut doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo_rectify::rectify_page;
    use crate::DocumentManager;
    use image::{ImageBuffer, Rgb};
    use std::path::PathBuf;

    const FULL_QUAD: PageQuad = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rustpdf-photoscan-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    /// Draws a synthetic portrait document photo: bright paper with dark text bars and a
    /// distinct coloured top-left corner stamp so all 4 rotations and EXIF orientations are
    /// unambiguously distinguishable.
    fn synthetic_document_photo(w: u32, h: u32, tl_color: [u8; 3]) -> RgbImage {
        let mut img = RgbImage::from_pixel(w, h, Rgb([246, 244, 240]));
        let x0 = (w as f32 * 0.10) as u32;
        let x1 = (w as f32 * 0.30) as u32;
        let y0 = (h as f32 * 0.08) as u32;
        let y1 = (h as f32 * 0.20) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, Rgb(tl_color));
            }
        }
        let bar_x0 = (w as f32 * 0.12) as u32;
        let bar_x1 = (w as f32 * 0.88) as u32;
        for line in 0..14u32 {
            let ly = (h as f32 * 0.28) as u32 + line * ((h as f32 * 0.042) as u32);
            let bar_h = ((h as f32 * 0.012) as u32).max(4);
            for y in ly..(ly + bar_h).min(h) {
                for x in bar_x0..bar_x1 {
                    if ((x - bar_x0) / 30) % 5 == 4 {
                        continue;
                    }
                    img.put_pixel(x, y, Rgb([28, 30, 34]));
                }
            }
        }
        img
    }

    fn encode_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        enc.encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .expect("encode jpeg");
        out
    }

    /// Builds a JPEG with EXIF Orientation (tag 0x0112), Camera Make (0x010F), Camera Model
    /// (0x0110), ImageDescription containing a fake GPS string (0x010E), plus a COM segment.
    fn build_exif_privacy_jpeg(
        upright: &RgbImage,
        orientation: u16,
        make: &str,
        model: &str,
        gps_marker: &str,
        comment: &str,
    ) -> Vec<u8> {
        let stored = match orientation {
            6 => image::imageops::rotate270(upright),
            8 => image::imageops::rotate90(upright),
            3 => image::imageops::rotate180(upright),
            _ => upright.clone(),
        };
        let raw_jpg = encode_jpeg(&stored, 92);

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());

        let desc_bytes = format!("{gps_marker}\0").into_bytes();
        let make_bytes = format!("{make}\0").into_bytes();
        let model_bytes = format!("{model}\0").into_bytes();

        let mut next_off = 62u32;
        let desc_off = next_off;
        next_off += desc_bytes.len() as u32;
        let make_off = next_off;
        next_off += make_bytes.len() as u32;
        let model_off = next_off;

        let push_ascii = |buf: &mut Vec<u8>, tag: u16, len: usize, off: u32| {
            buf.extend_from_slice(&tag.to_le_bytes());
            buf.extend_from_slice(&2u16.to_le_bytes());
            buf.extend_from_slice(&(len as u32).to_le_bytes());
            buf.extend_from_slice(&off.to_le_bytes());
        };

        push_ascii(&mut tiff, 0x010E, desc_bytes.len(), desc_off);
        push_ascii(&mut tiff, 0x010F, make_bytes.len(), make_off);
        push_ascii(&mut tiff, 0x0110, model_bytes.len(), model_off);
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&desc_bytes);
        tiff.extend_from_slice(&make_bytes);
        tiff.extend_from_slice(&model_bytes);

        let mut app1 = Vec::new();
        let app1_payload_len = 6 + tiff.len();
        app1.extend_from_slice(&[0xFF, 0xE1]);
        app1.extend_from_slice(&((app1_payload_len + 2) as u16).to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);

        let mut com = Vec::new();
        let com_bytes = comment.as_bytes();
        com.extend_from_slice(&[0xFF, 0xFE]);
        com.extend_from_slice(&((com_bytes.len() + 2) as u16).to_be_bytes());
        com.extend_from_slice(com_bytes);

        let mut out = Vec::with_capacity(raw_jpg.len() + app1.len() + com.len());
        out.extend_from_slice(&[0xFF, 0xD8]);
        out.extend_from_slice(&app1);
        out.extend_from_slice(&com);
        out.extend_from_slice(&raw_jpg[2..]);
        out
    }

    fn avg_region_rgb(img: &RgbImage, fx0: f32, fy0: f32, fx1: f32, fy1: f32) -> [f32; 3] {
        let (w, h) = img.dimensions();
        let x0 = ((w as f32 * fx0).floor() as u32).min(w.saturating_sub(1));
        let x1 = ((w as f32 * fx1).ceil() as u32).clamp(x0 + 1, w);
        let y0 = ((h as f32 * fy0).floor() as u32).min(h.saturating_sub(1));
        let y1 = ((h as f32 * fy1).ceil() as u32).clamp(y0 + 1, h);
        let mut sum = [0f64; 3];
        let mut cnt = 0f64;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = img.get_pixel(x, y).0;
                sum[0] += p[0] as f64;
                sum[1] += p[1] as f64;
                sum[2] += p[2] as f64;
                cnt += 1.0;
            }
        }
        [
            (sum[0] / cnt) as f32,
            (sum[1] / cnt) as f32,
            (sum[2] / cnt) as f32,
        ]
    }

    fn is_reddish(c: [f32; 3]) -> bool {
        c[0] > 150.0 && c[0] - c[1] > 70.0 && c[0] - c[2] > 70.0
    }

    fn is_bluish(c: [f32; 3]) -> bool {
        c[2] > 150.0 && c[2] - c[0] > 70.0 && c[2] - c[1] > 50.0
    }

    fn pdf_contains_ascii(pdf_bytes: &[u8], needle: &[u8]) -> bool {
        if pdf_bytes.windows(needle.len()).any(|w| w == needle) {
            return true;
        }
        if let Ok(doc) = lopdf::Document::load_mem(pdf_bytes) {
            for obj in doc.objects.values() {
                if let lopdf::Object::Stream(st) = obj {
                    if st.content.windows(needle.len()).any(|w| w == needle) {
                        return true;
                    }
                    if let Ok(dec) = st.decompressed_content() {
                        if dec.windows(needle.len()).any(|w| w == needle) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    #[test]
    fn test_multipage_photos_order_dimensions_four_rotations_and_exif() {
        let dir = temp_dir("multipage");
        let base_red = synthetic_document_photo(700, 1000, [225, 35, 35]);
        let base_blue = synthetic_document_photo(700, 1000, [30, 70, 225]);
        let p_red = dir.join("p_red.png");
        base_red.save(&p_red).unwrap();

        let p_exif = dir.join("p_exif6.jpg");
        let exif_jpg = build_exif_privacy_jpeg(
            &base_blue,
            6,
            "TestMake",
            "TestModel",
            "GPS_EXIF_CHECK",
            "TestComment",
        );
        std::fs::write(&p_exif, &exif_jpg).unwrap();

        let mgr = DocumentManager::new();
        let exif_info = mgr
            .analyze_photo(p_exif.to_str().unwrap())
            .expect("analyze EXIF photo");
        assert_eq!((exif_info.width_px, exif_info.height_px), (700, 1000));

        let disp_jpg = mgr
            .photo_display_jpeg(p_exif.to_str().unwrap(), 400)
            .expect("display jpeg");
        let disp_img = image::load_from_memory(&disp_jpg)
            .expect("decode display jpeg")
            .to_rgb8();
        assert!(disp_img.height() > disp_img.width());
        assert!(disp_img.width().max(disp_img.height()) <= 400);

        let expected_rect = rectify_page(&base_red, &FULL_QUAD).expect("rectify ref");
        let (exp_w, exp_h) = (expected_rect.width_pt, expected_rect.height_pt);

        let items = vec![
            PhotoScanItem {
                path: p_red.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
            PhotoScanItem {
                path: p_red.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 1,
            },
            PhotoScanItem {
                path: p_red.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 2,
            },
            PhotoScanItem {
                path: p_red.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 3,
            },
            PhotoScanItem {
                path: p_exif.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
        ];

        let opts = PhotoScanOptions {
            style: PhotoPageStyle::Scan,
            keep_color: true,
            text_weight: 0,
        };
        let cancel = AtomicBool::new(false);
        let mut progress_log = Vec::new();
        let doc = mgr
            .photos_to_scan_pdf(&items, &opts, &cancel, |p| progress_log.push(p))
            .expect("photos_to_scan_pdf");

        assert_eq!(doc.page_count, 5);
        assert!(doc.file_path.is_none(), "generated PDF must be unsaved");
        assert!(doc.dirty, "generated PDF must be marked dirty/unsaved");
        assert!(
            doc.file_name.starts_with("Scan ")
                && doc.file_name.ends_with(".pdf")
                && doc.file_name.len() == 19,
            "unexpected filename: {}",
            doc.file_name
        );
        assert!(!progress_log.is_empty());
        assert_eq!(progress_log.last().unwrap().done, 5);
        assert_eq!(progress_log.last().unwrap().total, 5);

        for (i, rot) in [0, 1, 2, 3, 0].iter().enumerate() {
            let p = &doc.pages[i];
            let (ew, eh) = if rot % 2 == 1 {
                (exp_h, exp_w)
            } else {
                (exp_w, exp_h)
            };
            assert!(
                (p.width_pt - ew).abs() < 1.5 && (p.height_pt - eh).abs() < 1.5,
                "page {i} (rot {rot}): got {}x{}, expected {ew}x{eh}",
                p.width_pt,
                p.height_pt
            );
        }

        let render_rgb = |page_idx: usize| -> RgbImage {
            let png = mgr.render_page_png(&doc.doc_id, page_idx, 1.0).unwrap();
            image::load_from_memory(&png).unwrap().to_rgb8()
        };
        assert!(is_reddish(avg_region_rgb(&render_rgb(0), 0.12, 0.10, 0.28, 0.18)));
        assert!(is_reddish(avg_region_rgb(&render_rgb(1), 0.82, 0.12, 0.90, 0.28)));
        assert!(is_reddish(avg_region_rgb(&render_rgb(2), 0.72, 0.82, 0.88, 0.90)));
        assert!(is_reddish(avg_region_rgb(&render_rgb(3), 0.10, 0.72, 0.18, 0.88)));
        assert!(is_bluish(avg_region_rgb(&render_rgb(4), 0.12, 0.10, 0.28, 0.18)));

        let detected = mgr
            .detect_scanned_pages(&doc.doc_id)
            .expect("detect_scanned_pages");
        assert!(
            detected.is_empty(),
            "cleaned photo-scan pages must not be detected as uncleaned scans: {detected:?}"
        );

        let saved_path = dir.join("saved.pdf");
        let saved = mgr
            .save_doc(&doc.doc_id, Some(saved_path.to_str().unwrap()))
            .expect("save generated pdf");
        assert!(!saved.dirty);
        let rotated = mgr
            .rotate_pages(&doc.doc_id, &[0], 1)
            .expect("rotate generated pdf");
        assert!(rotated.can_undo);
        let undone = mgr.undo(&doc.doc_id).expect("undo on generated pdf");
        assert_eq!(undone.page_count, 5);

        let tm = mgr
            .get_page_text_map(&doc.doc_id, 0)
            .expect("get_page_text_map");
        assert!(
            tm.has_unrecognized_images,
            "generated scan page must expose image region for on-demand OCR"
        );
        let _ = mgr
            .get_page_image_text_map(&doc.doc_id, 0)
            .expect("get_page_image_text_map must succeed");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_preview_matches_pdf_page_both_styles() {
        let dir = temp_dir("preview-match");
        let img = synthetic_document_photo(700, 1000, [220, 40, 40]);
        let path = dir.join("doc.png");
        img.save(&path).unwrap();

        let item = PhotoScanItem {
            path: path.to_string_lossy().into(),
            quad: FULL_QUAD,
            rotate_quarter: 0,
        };

        let mgr = DocumentManager::new();
        for style in [PhotoPageStyle::Scan, PhotoPageStyle::Photo] {
            let opts = PhotoScanOptions {
                style,
                keep_color: true,
                text_weight: 0,
            };
            let prev_bytes = mgr
                .preview_photo_scan(&item, &opts, 600)
                .expect("preview_photo_scan");
            let prev_img = image::load_from_memory(&prev_bytes)
                .expect("decode preview")
                .to_rgb8();

            let cancel = AtomicBool::new(false);
            let doc = mgr
                .photos_to_scan_pdf(std::slice::from_ref(&item), &opts, &cancel, |_| {})
                .expect("photos_to_scan_pdf");
            let pdf_png = mgr
                .render_page_png(&doc.doc_id, 0, 1.5)
                .expect("render generated page");
            let pdf_img = image::load_from_memory(&pdf_png).unwrap().to_rgb8();
            let pdf_resized = image::imageops::resize(
                &pdf_img,
                prev_img.width(),
                prev_img.height(),
                image::imageops::FilterType::Triangle,
            );

            let mut diff_sum = 0u64;
            let count = (prev_img.width() as u64) * (prev_img.height() as u64) * 3;
            for (&a, &b) in prev_img.as_raw().iter().zip(pdf_resized.as_raw().iter()) {
                diff_sum += (a as i32 - b as i32).unsigned_abs() as u64;
            }
            let mean_abs_diff = diff_sum as f64 / count.max(1) as f64;
            assert!(
                mean_abs_diff < 16.0,
                "style={style:?}: preview and PDF page diverged (MAD={mean_abs_diff:.2})"
            );
            mgr.close_doc(&doc.doc_id);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cancel_midway_leaves_no_session_and_corrupt_or_missing_names_file() {
        let dir = temp_dir("cancel-err");
        let img = synthetic_document_photo(500, 700, [200, 40, 40]);
        let p1 = dir.join("page_one.png");
        let p2 = dir.join("page_two_deleted.png");
        let p3 = dir.join("page_three_corrupt.jpg");
        img.save(&p1).unwrap();
        img.save(&p2).unwrap();
        std::fs::write(&p3, b"not a valid jpeg at all").unwrap();

        let mgr = DocumentManager::new();
        let (ids_before, _) = mgr.open_doc_ids();

        let items_ok = vec![
            PhotoScanItem {
                path: p1.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
            PhotoScanItem {
                path: p2.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
            PhotoScanItem {
                path: p1.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
        ];
        let opts = PhotoScanOptions {
            style: PhotoPageStyle::Photo,
            keep_color: true,
            text_weight: 0,
        };
        let cancel = AtomicBool::new(false);
        let cancel_ref = &cancel;
        let res = mgr.photos_to_scan_pdf(&items_ok, &opts, cancel_ref, |p| {
            if p.done >= 1 {
                cancel_ref.store(true, Ordering::Relaxed);
            }
        });
        assert!(res.is_err(), "cancelled batch must return Err");
        let (ids_after_cancel, _) = mgr.open_doc_ids();
        assert_eq!(
            ids_before, ids_after_cancel,
            "cancelled batch must not create a document"
        );

        let items_corrupt = vec![
            PhotoScanItem {
                path: p1.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
            PhotoScanItem {
                path: p3.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
            PhotoScanItem {
                path: p1.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            },
        ];
        let err_corrupt = mgr
            .photos_to_scan_pdf(&items_corrupt, &opts, &AtomicBool::new(false), |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            err_corrupt.contains("page_three_corrupt.jpg"),
            "corrupt error must include filename, got: {err_corrupt}"
        );

        let _ = mgr.analyze_photo(p2.to_str().unwrap()).expect("analyze p2");
        std::fs::remove_file(&p2).unwrap();
        let err_missing = mgr
            .photos_to_scan_pdf(&items_ok, &opts, &AtomicBool::new(false), |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            err_missing.contains("page_two_deleted.png"),
            "deleted-file error must include filename, got: {err_missing}"
        );
        let (ids_after_err, _) = mgr.open_doc_ids();
        assert_eq!(ids_before, ids_after_err);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_privacy_strips_gps_camera_model_and_comments_from_saved_pdf() {
        let dir = temp_dir("privacy");
        let img = synthetic_document_photo(600, 850, [210, 40, 40]);
        let make = "CameraSecretMake987";
        let model = "PhoneSecretModel456";
        let gps = "GPS_LAT_21_0285_LON_105_8542";
        let comment = "PRIVATE_COMMENT_XYZ789";

        let jpg_path = dir.join("private_photo.jpg");
        let jpg_bytes = build_exif_privacy_jpeg(&img, 6, make, model, gps, comment);
        assert!(jpg_bytes.windows(gps.len()).any(|w| w == gps.as_bytes()));
        std::fs::write(&jpg_path, &jpg_bytes).unwrap();

        let item = PhotoScanItem {
            path: jpg_path.to_string_lossy().into(),
            quad: FULL_QUAD,
            rotate_quarter: 0,
        };
        let mgr = DocumentManager::new();
        for style in [PhotoPageStyle::Scan, PhotoPageStyle::Photo] {
            let opts = PhotoScanOptions {
                style,
                keep_color: true,
                text_weight: 0,
            };
            let doc = mgr
                .photos_to_scan_pdf(
                    std::slice::from_ref(&item),
                    &opts,
                    &AtomicBool::new(false),
                    |_| {},
                )
                .expect("create pdf");
            let out_pdf = dir.join(format!("out_{style:?}.pdf"));
            mgr.save_doc(&doc.doc_id, Some(out_pdf.to_str().unwrap()))
                .expect("save pdf");
            let saved_bytes = std::fs::read(&out_pdf).unwrap();
            for secret in [make, model, gps, comment] {
                assert!(
                    !pdf_contains_ascii(&saved_bytes, secret.as_bytes()),
                    "style={style:?}: leaked private string '{secret}' into saved PDF!"
                );
            }
            mgr.close_doc(&doc.doc_id);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_memory_20_photos_12mp_keeps_at_most_two_decoded() {
        let dir = temp_dir("mem-12mp");

        let img_12mp: RgbImage = ImageBuffer::from_pixel(4000, 3000, Rgb([242, 240, 236]));
        let jpg_bytes = encode_jpeg(&img_12mp, 75);
        drop(img_12mp);

        let mut paths = Vec::with_capacity(20);
        for i in 0..20 {
            let p = dir.join(format!("photo_{i:02}.jpg"));
            std::fs::write(&p, &jpg_bytes).unwrap();
            paths.push(p);
        }

        let mgr = DocumentManager::new();

        for p in paths.iter().take(5) {
            let _ = mgr
                .photo_display_jpeg(p.to_str().unwrap(), 200)
                .expect("display jpeg 12mp");
            let (entries, bytes) = mgr.photo_cache_stats();
            assert!(entries <= MAX_PHOTO_CACHE_ENTRIES);
            assert!(bytes <= MAX_PHOTO_CACHE_BYTES);
        }

        let items: Vec<PhotoScanItem> = paths
            .iter()
            .map(|p| PhotoScanItem {
                path: p.to_string_lossy().into(),
                quad: FULL_QUAD,
                rotate_quarter: 0,
            })
            .collect();
        let opts = PhotoScanOptions {
            style: PhotoPageStyle::Photo,
            keep_color: true,
            text_weight: 0,
        };
        let doc = mgr
            .photos_to_scan_pdf(&items, &opts, &AtomicBool::new(false), |_| {})
            .expect("20x 12MP pdf");
        assert_eq!(doc.page_count, 20);

        let (_live, peak, total) = mgr.photo_observer_stats();
        assert!(total >= 20, "expected >= 20 decodes, got {total}");
        assert!(
            peak <= 2,
            "peak simultaneously decoded 12MP images must be <= 2, got {peak}"
        );

        mgr.clear_photo_scan_cache();
        let (live_after, _, _) = mgr.photo_observer_stats();
        let (entries_after, bytes_after) = mgr.photo_cache_stats();
        assert_eq!(
            live_after, 0,
            "clear_photo_scan_cache must release all decoded images"
        );
        assert_eq!((entries_after, bytes_after), (0, 0));

        mgr.close_doc(&doc.doc_id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_preview_cancellation_aborts_early() {
        let dir = temp_dir("prev-cancel");
        let img = synthetic_document_photo(500, 700, [210, 40, 40]);
        let path = dir.join("p.png");
        img.save(&path).unwrap();
        let item = PhotoScanItem {
            path: path.to_string_lossy().into(),
            quad: FULL_QUAD,
            rotate_quarter: 0,
        };
        let cache = Mutex::new(PhotoDecodeCache::default());
        let pre_cancelled = AtomicBool::new(true);
        let err = preview_photo_scan_cached(
            &cache,
            &item,
            &PhotoScanOptions::default(),
            400,
            &pre_cancelled,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("cancelled"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_clear_during_inflight_decode_does_not_repopulate_cache() {
        let dir = temp_dir("clear-race");
        let img = synthetic_document_photo(320, 420, [190, 40, 40]);
        let path = dir.join("inflight.png");
        img.save(&path).unwrap();

        let cache = Arc::new(Mutex::new(PhotoDecodeCache::default()));
        let decoded_ready = Arc::new(std::sync::Barrier::new(2));
        let clear_done = Arc::new(std::sync::Barrier::new(2));

        let worker_cache = Arc::clone(&cache);
        let worker_path = path.to_string_lossy().into_owned();
        let worker_ready = Arc::clone(&decoded_ready);
        let worker_clear = Arc::clone(&clear_done);
        let handle = std::thread::spawn(move || {
            let decoded = get_or_decode_photo_with_hook(&worker_cache, &worker_path, true, || {
                // Signal main thread that decode finished while lock is NOT held,
                // then wait until main thread runs clear() before attempting cache insert.
                worker_ready.wait();
                worker_clear.wait();
            })
            .expect("inflight decode");
            drop(decoded);
        });

        decoded_ready.wait();
        cache.lock().unwrap().clear();
        clear_done.wait();
        handle.join().expect("worker joined");

        let guard = cache.lock().unwrap();
        assert_eq!(
            guard.stats(),
            (0, 0),
            "in-flight decode started before clear() must not repopulate cache"
        );
        let (live, _, _) = guard.observer_stats();
        assert_eq!(live, 0, "no decoded image may remain alive after clear()");
        drop(guard);

        // Subsequent decode after clear() starts at the new generation and caches normally.
        let fresh = get_or_decode_photo(&cache, path.to_str().unwrap(), true).expect("fresh");
        drop(fresh);
        let (entries, bytes) = cache.lock().unwrap().stats();
        assert_eq!(entries, 1);
        assert!(bytes > 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
