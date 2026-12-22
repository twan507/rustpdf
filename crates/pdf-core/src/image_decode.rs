use crate::types::{PdfError, PdfResult};
use image::RgbaImage;
use std::path::Path;

/// Decode any supported image format into an 8-bit straight-alpha RGBA image.
///
/// Pipeline:
/// 1. `image` crate (PNG, JPEG/JFIF, WebP, BMP, GIF, TIFF, ICO, TGA, PNM, QOI)
/// 2. Pure-Rust `av1oxide` (AVIF / AV1, BSD-2-Clause, zero NASM/C dependencies)
/// 3. Windows Imaging Component (WinRT `BitmapDecoder`) fallback for HEIC/HEIF/JXL/RAW
pub fn decode_image_to_rgba(bytes: &[u8]) -> PdfResult<RgbaImage> {
    if let Ok(img) = image::load_from_memory(bytes) {
        return Ok(img.to_rgba8());
    }

    if let Ok(rgba) = decode_avif(bytes) {
        return Ok(rgba);
    }

    #[cfg(windows)]
    if let Ok(rgba) = decode_with_windows_wic(bytes) {
        return Ok(rgba);
    }

    Err(PdfError::Other(
        "Unsupported or corrupted image format. Supported: PNG, JPEG, WebP, AVIF, BMP, GIF, TIFF, ICO, TGA, QOI, HEIC/HEIF."
            .into(),
    ))
}

pub fn decode_image_path_to_rgba<P: AsRef<Path>>(path: P) -> PdfResult<RgbaImage> {
    let bytes = std::fs::read(path.as_ref())?;
    decode_image_to_rgba(&bytes)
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
fn decode_with_windows_wic(bytes: &[u8]) -> Result<RgbaImage, String> {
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

    RgbaImage::from_raw(w, h, raw.as_slice().to_vec())
        .ok_or_else(|| "WIC RGBA buffer size mismatch".into())
}
