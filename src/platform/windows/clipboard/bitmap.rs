//! Decode on the worker after releasing the system clipboard. Persist a PNG
//! and publish both PNG and an alpha-preserving DIB for Win32 consumers.
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
    codecs::{bmp::BmpDecoder, png::PngEncoder},
};
use std::io::Cursor;

pub(super) const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 16_384;
const HEADER: usize = 124;
const TOO_LARGE: &str = "图片尺寸或内存超过限制";
const INVALID: &str = "无法读取剪贴板图片";

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_BYTES as u64);
    limits
}

fn decode(mut decoder: impl ImageDecoder) -> Result<DynamicImage, String> {
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || w > MAX_SIDE
        || h > MAX_SIDE
        || u64::from(w) * u64::from(h) * 4 > MAX_BYTES as u64
        || decoder.total_bytes() > MAX_BYTES as u64
    {
        return Err(TOO_LARGE.into());
    }
    decoder.set_limits(limits()).map_err(|_| TOO_LARGE)?;
    DynamicImage::from_decoder(decoder).map_err(|_| INVALID.into())
}

fn encoded(data: &[u8]) -> Result<DynamicImage, String> {
    if data.len() > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    let format = image::guess_format(data).map_err(|_| INVALID)?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
    ) {
        return Err(INVALID.into());
    }
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits());
    decode(reader.into_decoder().map_err(|_| INVALID)?)
}

fn dib(mut bytes: Vec<u8>) -> Result<DynamicImage, String> {
    if bytes.len() < 12 || bytes.len() > MAX_BYTES + 4096 {
        return Err(INVALID.into());
    }
    let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    if size > bytes.len() {
        return Err(INVALID.into());
    }
    if matches!(size, 108 | 124) && bytes[16..20] == 3u32.to_le_bytes() {
        // Packed CF_DIBV5 embeds the masks inside the header. Normalize it
        // to BITMAPV3INFOHEADER so the decoder starts at the first pixel
        // rather than expecting three more masks following the V4/V5 header.
        bytes[..4].copy_from_slice(&56u32.to_le_bytes());
        bytes.drain(56..size);
    }
    decode(BmpDecoder::new_without_file_header(Cursor::new(bytes)).map_err(|_| INVALID)?)
}

pub(super) fn to_png(bytes: Vec<u8>, is_dib: bool) -> Result<(Vec<u8>, DynamicImage), String> {
    let image = if is_dib {
        dib(bytes)?
    } else {
        encoded(&bytes)?
    }
    .into_rgba8();
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|_| "图片编码失败")?;
    if png.len() > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    Ok((png, DynamicImage::ImageRgba8(image)))
}

pub(super) fn to_dibv5(png: &[u8]) -> Result<Vec<u8>, String> {
    let image = encoded(png)?.into_rgba8();
    let mut bytes = vec![0; HEADER];
    let mut set = |index: usize, value: u32| {
        bytes[index..index + 4].copy_from_slice(&value.to_le_bytes());
    };
    set(0, HEADER as u32);
    set(4, image.width());
    set(8, image.height());
    set(12, 1 | (32 << 16)); // planes, bits per pixel
    set(16, 3); // BI_BITFIELDS
    set(20, image.as_raw().len() as u32);
    set(40, 0x00ff_0000);
    set(44, 0x0000_ff00);
    set(48, 0x0000_00ff);
    set(52, 0xff00_0000);
    set(56, 0x7352_4742); // LCS_sRGB
    set(108, 4); // LCS_GM_IMAGES
    bytes.reserve(image.as_raw().len());
    for row in image.rows().rev() {
        for pixel in row {
            let [r, g, b, a] = pixel.0;
            bytes.extend_from_slice(&[b, g, r, a]);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_dib_round_trip_preserves_colour_alpha_and_orientation() {
        let pixels = [1, 2, 3, 255, 4, 5, 6, 0, 7, 8, 9, 122, 10, 11, 12, 245];
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&pixels, 2, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        let packed = to_dibv5(&png).unwrap();
        assert_eq!(&packed[HEADER..HEADER + 4], &[9, 8, 7, 122]);
        let (reread, decoded) = to_png(packed, true).unwrap();
        assert_eq!(decoded.into_rgba8().as_raw(), &pixels);
        assert_eq!(encoded(&reread).unwrap().into_rgba8().as_raw(), &pixels);
    }

    #[test]
    fn legacy_24_bit_dib_handles_row_padding_and_rejects_truncation() {
        let mut data = vec![0; 40];
        data[0] = 40;
        data[4] = 1;
        data[8] = 1;
        data[12] = 1;
        data[14] = 24;
        data.extend([31, 32, 33, 0]);
        assert_eq!(
            dib(data.clone()).unwrap().into_rgb8().as_raw(),
            &[33, 32, 31]
        );
        data.truncate(41);
        assert!(dib(data.clone()).is_err());
        data[4..8].copy_from_slice(&17_000u32.to_le_bytes());
        assert!(dib(data).is_err());
        assert!(dib(vec![0xff; 42]).is_err());
    }
}
