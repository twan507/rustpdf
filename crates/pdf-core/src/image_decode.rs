use crate::pdfium_ffi::{
    FpdfFileAccess, FpdfPage, FpdfPageObject, PdfiumApi, FPDF_BITMAP_BGRA, FPDF_BITMAP_BGRX,
};
use crate::types::{PdfError, PdfResult};
use image::RgbaImage;
use std::ffi::{c_int, c_ulong, c_void};
use std::path::Path;

const JPEG_REENCODE_QUALITY: u8 = 92;

/// Decode any supported image format into an 8-bit straight-alpha RGBA image,
/// oriented upright according to EXIF / container orientation metadata.
///
/// Pipeline:
/// 1. `image` crate (PNG, JPEG/JFIF, WebP, BMP, GIF, TIFF, ICO, TGA, PNM, QOI) — applies
///    EXIF orientation via `ImageDecoder::orientation` + `DynamicImage::apply_orientation`.
/// 2. Pure-Rust `av1oxide` (AVIF / AV1, BSD-2-Clause, zero NASM/C dependencies) — `irot` and
///    `imir` container transforms are already applied by `av1oxide::avif::decode_rgba8`.
/// 3. Windows Imaging Component (WinRT `BitmapDecoder`) fallback for HEIC/HEIF/JXL/RAW —
///    parameterless `GetSoftwareBitmapAsync()` defaults to `ExifOrientationMode::RespectExifOrientation`
///    and applies EXIF / `WICHeifOrientation` (`irot`/`imir`) once inside WIC.
pub fn decode_image_to_rgba(bytes: &[u8]) -> PdfResult<RgbaImage> {
    decode_image_to_rgba_with_kind(bytes).map(|(rgba, _)| rgba)
}

fn decode_image_to_rgba_with_kind(bytes: &[u8]) -> PdfResult<(RgbaImage, bool)> {
    if let Some(rgba) = decode_with_image_crate(bytes) {
        return Ok((rgba, is_webp_lossy(bytes)));
    }

    if let Ok(rgba) = decode_avif(bytes) {
        return Ok((rgba, true));
    }

    #[cfg(windows)]
    if let Ok((rgba, wic_lossy)) = decode_with_windows_wic_with_kind(bytes) {
        return Ok((rgba, wic_lossy));
    }

    Err(PdfError::Other(
        "Unsupported or corrupted image format. Supported: PNG, JPEG, WebP, AVIF, BMP, GIF, TIFF, ICO, TGA, QOI, HEIC/HEIF."
            .into(),
    ))
}

fn decode_with_image_crate(bytes: &[u8]) -> Option<RgbaImage> {
    use image::metadata::Orientation;
    use image::{DynamicImage, ImageDecoder, ImageReader};

    let oriented = (|| -> image::ImageResult<DynamicImage> {
        let reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
        let mut decoder = reader.into_decoder()?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let mut img = DynamicImage::from_decoder(decoder)?;
        img.apply_orientation(orientation);
        Ok(img)
    })();

    if let Ok(img) = oriented {
        return Some(img.to_rgba8());
    }
    // Keep legacy behaviour if reading malformed EXIF metadata disrupted the decoder.
    image::load_from_memory(bytes).ok().map(|img| img.to_rgba8())
}

pub fn decode_image_path_to_rgba<P: AsRef<Path>>(path: P) -> PdfResult<RgbaImage> {
    let bytes = std::fs::read(path.as_ref())?;
    decode_image_to_rgba(&bytes)
}

pub(crate) struct PreparedPdfImage {
    pub width: u32,
    pub height: u32,
    payload: PreparedPdfImagePayload,
}

enum PreparedPdfImagePayload {
    Jpeg(Vec<u8>),
    OpaqueBgrx(Vec<u8>),
    TransparentBgra(Vec<u8>),
}

struct StrippedJpeg {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    components: u8,
}

/// Inspect a JPEG stream and strip privacy metadata (APP1 EXIF/XMP/GPS/thumbnail,
/// APP0 thumbnails / JFXX / non-JFIF APP0, non-ICC APP2 such as MPF/FPXR, APP13, COM,
/// other vendor APPn) and any trailing bytes after EOI.
///
/// Keeps only the 14-byte APP0 `JFIF\0` header (with Xthumbnail/Ythumbnail zeroed),
/// APP2 `ICC_PROFILE\0` chunks, APP14 (Adobe color transform), and every segment needed
/// for 8-bit grayscale or 3-channel YCbCr/RGB decoding (SOF0/1/2, DQT, DHT, DRI, SOS,
/// EOI). Short or malformed JFIF segments are dropped without rejecting the image.
/// Returns `None` for CMYK/YCCK, >8-bit, arithmetic/lossless/hierarchical frames,
/// truncated/malformed streams, or anything uncertain so the caller falls back to the
/// decoded bitmap path.
fn inspect_and_strip_jpeg(bytes: &[u8]) -> Option<StrippedJpeg> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }

    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&[0xFF, 0xD8]);

    let mut pos = 2usize;
    let mut sof: Option<(u32, u32, u8)> = None;
    let mut adobe_transform: Option<u8> = None;
    let mut seen_dqt = false;
    let mut seen_dht = false;
    let mut seen_sos = false;

    loop {
        if pos >= bytes.len() || bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;

        if marker == 0xD9 {
            let (width, height, components) = sof?;
            if !seen_dqt || !seen_dht || !seen_sos {
                return None;
            }
            match components {
                3 if !matches!(adobe_transform, None | Some(0) | Some(1)) => return None,
                1 if !matches!(adobe_transform, None | Some(0)) => return None,
                _ => {}
            }
            out.extend_from_slice(&[0xFF, 0xD9]);
            return Some(StrippedJpeg {
                bytes: out,
                width,
                height,
                components,
            });
        }

        // Standalone markers other than EOI should not appear at segment level.
        if marker == 0x00 || marker == 0x01 || marker == 0xD8 || (0xD0..=0xD7).contains(&marker) {
            return None;
        }

        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        let seg_raw = &bytes[pos..pos + seg_len];
        let payload = &seg_raw[2..];
        pos += seg_len;

        match marker {
            0xC0..=0xC2 => {
                if sof.is_some() || payload.len() < 6 {
                    return None;
                }
                let precision = payload[0];
                if precision != 8 {
                    return None;
                }
                let height = u16::from_be_bytes([payload[1], payload[2]]) as u32;
                let width = u16::from_be_bytes([payload[3], payload[4]]) as u32;
                let components = payload[5];
                if width == 0 || height == 0 || (components != 1 && components != 3) {
                    return None;
                }
                if payload.len() != 6 + 3 * (components as usize) {
                    return None;
                }
                sof = Some((width, height, components));
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_raw);
            }
            0xC4 => {
                seen_dht = true;
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_raw);
            }
            0xDB => {
                seen_dqt = true;
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_raw);
            }
            0xDD => {
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_raw);
            }
            0xE0 => {
                // Keep only a valid JFIF header, trimmed to its 14-byte base with thumbnail
                // dimensions zeroed. Drop JFXX, short/corrupt JFIF, and any other APP0.
                if payload.len() >= 14 && payload.starts_with(b"JFIF\0") {
                    let thumb_bytes = (payload[12] as usize) * (payload[13] as usize) * 3;
                    if 14 + thumb_bytes <= payload.len() {
                        out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
                        out.extend_from_slice(&payload[..12]);
                        out.extend_from_slice(&[0, 0]);
                    }
                }
            }
            0xE2 => {
                // Keep only ICC_PROFILE chunks; drop MPF, FPXR, and any other APP2 payload.
                if payload.starts_with(b"ICC_PROFILE\0") {
                    out.extend_from_slice(&[0xFF, 0xE2]);
                    out.extend_from_slice(seg_raw);
                }
            }
            0xEE => {
                if payload.len() >= 12 && payload.starts_with(b"Adobe") {
                    adobe_transform = Some(payload[11]);
                }
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_raw);
            }
            // Strip APP1 (EXIF/XMP/GPS/thumbnail), APP13 (IPTC/Photoshop), COM, and other vendor APPn.
            0xE1 | 0xE3..=0xED | 0xEF | 0xFE => {}
            0xDA => {
                if sof.is_none() || payload.is_empty() {
                    return None;
                }
                let ns = payload[0] as usize;
                if ns == 0 || payload.len() != 1 + 2 * ns + 3 {
                    return None;
                }
                out.extend_from_slice(&[0xFF, 0xDA]);
                out.extend_from_slice(seg_raw);
                seen_sos = true;

                let scan_start = pos;
                let mut i = pos;
                let scan_end = loop {
                    let rel = bytes[i..].iter().position(|&b| b == 0xFF)?;
                    let ff_pos = i + rel;
                    let mut j = ff_pos + 1;
                    if j >= bytes.len() {
                        return None;
                    }
                    let b = bytes[j];
                    if b == 0x00 || (0xD0..=0xD7).contains(&b) {
                        i = j + 1;
                        continue;
                    }
                    while j < bytes.len() && bytes[j] == 0xFF {
                        j += 1;
                    }
                    if j >= bytes.len() {
                        return None;
                    }
                    let next_m = bytes[j];
                    if next_m == 0x00 {
                        return None;
                    }
                    if (0xD0..=0xD7).contains(&next_m) {
                        i = j + 1;
                        continue;
                    }
                    break ff_pos;
                };
                out.extend_from_slice(&bytes[scan_start..scan_end]);
                pos = scan_end;
            }
            // Reject lossless/arithmetic/differential/hierarchical/DNL/unknown markers.
            _ => return None,
        }
    }
}

/// Returns true if `bytes` is a RIFF/WebP stream carrying a lossy `VP8 ` bitstream.
/// Returns false for lossless `VP8L` and non-WebP inputs.
pub(crate) fn is_webp_lossy(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let fourcc = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if fourcc == b"VP8 " {
            return true;
        }
        if fourcc == b"VP8L" {
            return false;
        }
        let padded = chunk_size.saturating_add(chunk_size & 1);
        let Some(next) = pos.checked_add(8).and_then(|p| p.checked_add(padded)) else {
            break;
        };
        if next > bytes.len() {
            break;
        }
        pos = next;
    }
    false
}

/// Returns true if `bytes` begins with an ISO BMFF `ftyp` box declaring HEIC/HEIF or AVIF brands.
pub(crate) fn is_heif_or_avif_container(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = if box_size == 0 {
        bytes.len()
    } else {
        box_size.min(bytes.len())
    };
    const BRANDS: &[&[u8; 4]] = &[
        b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm", b"hevs", b"mif1", b"msf1",
        b"avif", b"avis",
    ];
    if BRANDS.iter().any(|b| &bytes[8..12] == *b) {
        return true;
    }
    let mut off = 16usize;
    while off + 4 <= end {
        if BRANDS.iter().any(|b| &bytes[off..off + 4] == *b) {
            return true;
        }
        off += 4;
    }
    false
}

fn prepare_jpeg_for_pdf(img_bytes: &[u8]) -> Option<PreparedPdfImage> {
    use image::metadata::Orientation;
    use image::{DynamicImage, ImageDecoder};

    let stripped = inspect_and_strip_jpeg(img_bytes)?;
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(img_bytes)).ok()?;
    let (dec_w, dec_h) = decoder.dimensions();
    if dec_w != stripped.width || dec_h != stripped.height {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

    if orientation == Orientation::NoTransforms {
        return Some(PreparedPdfImage {
            width: stripped.width,
            height: stripped.height,
            payload: PreparedPdfImagePayload::Jpeg(stripped.bytes),
        });
    }

    // EXIF orientation != 1: decode, orient upright, and re-encode JPEG at quality 92.
    let mut dyn_img = DynamicImage::from_decoder(decoder).ok()?;
    dyn_img.apply_orientation(orientation);
    let (w, h) = (dyn_img.width(), dyn_img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let reencoded = if stripped.components == 1 {
        let gray = dyn_img.to_luma8();
        crate::compress::encode_jpeg_moz(gray.as_raw(), w, h, JPEG_REENCODE_QUALITY, true).ok()?
    } else {
        let rgb = dyn_img.to_rgb8();
        crate::compress::encode_jpeg_moz(rgb.as_raw(), w, h, JPEG_REENCODE_QUALITY, false).ok()?
    };
    Some(PreparedPdfImage {
        width: w,
        height: h,
        payload: PreparedPdfImagePayload::Jpeg(reencoded),
    })
}

fn prepared_bitmap_from_rgba(rgba: RgbaImage) -> PdfResult<PreparedPdfImage> {
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err(PdfError::Other("Image has zero width or height".into()));
    }
    let has_transparency = rgba
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] < 255);
    let mut bgra = rgba.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let payload = if has_transparency {
        PreparedPdfImagePayload::TransparentBgra(bgra)
    } else {
        PreparedPdfImagePayload::OpaqueBgrx(bgra)
    };
    Ok(PreparedPdfImage {
        width,
        height,
        payload,
    })
}

/// Prepare encoded image bytes for embedding into a PDF image object:
/// - 8-bit grayscale or 3-channel YCbCr/RGB JPEG with EXIF orientation 1 (or none):
///   strip privacy metadata and post-EOI trailing bytes, then pass through raw `/DCTDecode`.
/// - 8-bit grayscale or 3-channel JPEG with EXIF orientation 2..=8:
///   decode, rotate upright, and re-encode JPEG at quality 92.
/// - CMYK/YCCK, malformed, or uncertain JPEGs: fall back to decoded bitmap (unchanged colors).
/// - Opaque lossy formats (HEIC, AVIF, WebP lossy): re-encode JPEG at quality 92.
/// - Lossless formats (PNG, BMP, TIFF, WebP lossless, etc.): keep exact pixels, using
///   `FPDF_BITMAP_BGRX` when opaque (no `/SMask`) and `FPDF_BITMAP_BGRA` when transparent.
pub(crate) fn prepare_image_for_pdf(img_bytes: &[u8]) -> PdfResult<PreparedPdfImage> {
    if img_bytes.starts_with(&[0xFF, 0xD8]) {
        if let Some(prepared) = prepare_jpeg_for_pdf(img_bytes) {
            return Ok(prepared);
        }
    }

    let (rgba, is_lossy_source) = decode_image_to_rgba_with_kind(img_bytes)?;
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err(PdfError::Other("Image has zero width or height".into()));
    }
    let has_transparency = rgba
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] < 255);

    if !has_transparency && is_lossy_source {
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for px in rgba.as_raw().as_chunks::<4>().0 {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        }
        if let Ok(jpg) =
            crate::compress::encode_jpeg_moz(&rgb, width, height, JPEG_REENCODE_QUALITY, false)
        {
            return Ok(PreparedPdfImage {
                width,
                height,
                payload: PreparedPdfImagePayload::Jpeg(jpg),
            });
        }
    }

    prepared_bitmap_from_rgba(rgba)
}

struct JpegMemAccess<'a> {
    data: &'a [u8],
}

unsafe extern "C" fn jpeg_mem_get_block(
    param: *mut c_void,
    position: c_ulong,
    p_buf: *mut u8,
    size: c_ulong,
) -> c_int {
    if param.is_null() || p_buf.is_null() {
        return 0;
    }
    let ma = &*(param as *const JpegMemAccess<'_>);
    let pos = position as usize;
    let sz = size as usize;
    if pos.saturating_add(sz) > ma.data.len() {
        return 0;
    }
    std::ptr::copy_nonoverlapping(ma.data.as_ptr().add(pos), p_buf, sz);
    1
}

fn load_bitmap_payload_into_obj(
    api: &PdfiumApi,
    page: FpdfPage,
    img_obj: FpdfPageObject,
    prepared: &mut PreparedPdfImage,
) -> PdfResult<()> {
    let (fmt, buf) = match &mut prepared.payload {
        PreparedPdfImagePayload::OpaqueBgrx(b) => (FPDF_BITMAP_BGRX, b),
        PreparedPdfImagePayload::TransparentBgra(b) => (FPDF_BITMAP_BGRA, b),
        PreparedPdfImagePayload::Jpeg(_) => {
            return Err(PdfError::Other("Expected bitmap payload".into()));
        }
    };
    let stride = (prepared.width as usize)
        .checked_mul(4)
        .and_then(|s| c_int::try_from(s).ok())
        .ok_or_else(|| PdfError::Other("Image stride overflow".into()))?;
    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            prepared.width as c_int,
            prepared.height as c_int,
            fmt,
            buf.as_mut_ptr() as *mut c_void,
            stride,
        );
        if bmp.is_null() {
            return Err(PdfError::Other("FPDFBitmap_CreateEx failed".into()));
        }
        let mut p_handle = page;
        let ok = (api.fpdf_image_obj_set_bitmap)(&mut p_handle, 1, img_obj, bmp);
        (api.fpdf_bitmap_destroy)(bmp);
        if ok == 0 {
            return Err(PdfError::Other("FPDFImageObj_SetBitmap failed".into()));
        }
    }
    Ok(())
}

/// Load a prepared image into a PDFium image page object.
///
/// Shared by `append_image_page`, `insert_image_object`, and `replace_image_object`.
/// Falls back to decoding `fallback_bytes` into a bitmap if PDFium rejects an inline JPEG stream.
pub(crate) fn load_prepared_image_into_obj(
    api: &PdfiumApi,
    page: FpdfPage,
    img_obj: FpdfPageObject,
    prepared: &mut PreparedPdfImage,
    fallback_bytes: &[u8],
) -> PdfResult<()> {
    match &mut prepared.payload {
        PreparedPdfImagePayload::Jpeg(jpg) => {
            let loaded = if let Ok(file_len) = c_ulong::try_from(jpg.len()) {
                let mut ma = JpegMemAccess { data: jpg };
                let mut fa = FpdfFileAccess {
                    file_len,
                    get_block: jpeg_mem_get_block,
                    param: (&mut ma as *mut JpegMemAccess<'_>) as *mut c_void,
                };
                let mut p_handle = page;
                unsafe {
                    (api.fpdf_image_obj_load_jpeg_file_inline)(&mut p_handle, 1, img_obj, &mut fa)
                        != 0
                }
            } else {
                false
            };
            if loaded {
                return Ok(());
            }
            let rgba = decode_image_to_rgba(fallback_bytes)?;
            let mut fb = prepared_bitmap_from_rgba(rgba)?;
            load_bitmap_payload_into_obj(api, page, img_obj, &mut fb)
        }
        PreparedPdfImagePayload::OpaqueBgrx(_) | PreparedPdfImagePayload::TransparentBgra(_) => {
            load_bitmap_payload_into_obj(api, page, img_obj, prepared)
        }
    }
}

fn decode_avif(bytes: &[u8]) -> Result<RgbaImage, String> {
    if !av1oxide::avif::probe(bytes) {
        return Err("Not an AVIF stream".into());
    }
    let decoded = av1oxide::avif::decode_rgba8(bytes).map_err(|e| e.to_string())?;
    RgbaImage::from_raw(decoded.width, decoded.height, decoded.pixels)
        .ok_or_else(|| "AVIF RGBA buffer size mismatch".into())
}

#[cfg(windows)]
fn decode_with_windows_wic_with_kind(bytes: &[u8]) -> Result<(RgbaImage, bool), String> {
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, SoftwareBitmap,
    };
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Storage::Streams::{Buffer, InMemoryRandomAccessStream};

    crate::keep_com_alive();
    let stream = InMemoryRandomAccessStream::new().map_err(|e| e.to_string())?;
    let ibuf = CryptographicBuffer::CreateFromByteArray(bytes).map_err(|e| e.to_string())?;
    stream
        .WriteAsync(&ibuf)
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|e| e.to_string())?;
    stream.Seek(0).map_err(|e| e.to_string())?;

    let decoder = BitmapDecoder::CreateAsync(&stream)
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|e| e.to_string())?;
    let is_heif_codec = decoder
        .DecoderInformation()
        .and_then(|info| info.CodecId())
        .ok()
        .zip(BitmapDecoder::HeifDecoderId().ok())
        .is_some_and(|(codec_id, heif_id)| codec_id == heif_id);
    let is_lossy = is_heif_codec || is_heif_or_avif_container(bytes) || is_webp_lossy(bytes);
    // Parameterless `GetSoftwareBitmapAsync()` uses `ExifOrientationMode::RespectExifOrientation`
    // and `ColorManagementMode::ColorManageToSRgb`, so WIC applies EXIF / HEIF (`irot`/`imir`)
    // orientation once here and we must not rotate a second time afterwards.
    let bmp = decoder
        .GetSoftwareBitmapAsync()
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|e| e.to_string())?;
    let rgba_bmp = SoftwareBitmap::ConvertWithAlpha(
        &bmp,
        BitmapPixelFormat::Rgba8,
        BitmapAlphaMode::Straight,
    )
    .map_err(|e| e.to_string())?;

    let w = rgba_bmp.PixelWidth().map_err(|e| e.to_string())? as u32;
    let h = rgba_bmp.PixelHeight().map_err(|e| e.to_string())? as u32;
    if w == 0 || h == 0 {
        return Err("WIC decoded empty image".into());
    }
    let byte_len = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "WIC image dimensions overflow".to_string())?;
    let out_buf = Buffer::Create(byte_len).map_err(|e| e.to_string())?;
    rgba_bmp
        .CopyToBuffer(&out_buf)
        .map_err(|e| e.to_string())?;
    let mut raw = windows::core::Array::new();
    CryptographicBuffer::CopyToByteArray(&out_buf, &mut raw).map_err(|e| e.to_string())?;
    let _ = rgba_bmp.Close();
    let _ = bmp.Close();

    let rgba = RgbaImage::from_raw(w, h, raw.as_slice().to_vec())
        .ok_or_else(|| "WIC RGBA buffer size mismatch".to_string())?;
    Ok((rgba, is_lossy))
}

#[cfg(all(windows, test))]
pub(crate) fn decode_with_windows_wic_for_test(bytes: &[u8]) -> Result<RgbaImage, String> {
    decode_with_windows_wic_with_kind(bytes).map(|(rgba, _)| rgba)
}
