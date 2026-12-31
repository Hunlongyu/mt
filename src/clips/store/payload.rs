use super::Payload;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

pub(super) const MAX_HTML: usize = 4_000_000;
pub(super) const MAX_IMAGE: usize = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 16_384;
const MAX_FORMAT_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub png: Vec<u8>,
}

pub(super) fn validate(data: &Payload) -> Result<(), String> {
    if data.text.is_empty()
        && data.files.is_empty()
        && data.html.is_empty()
        && data.image.is_empty()
        && data.formats.is_empty()
    {
        return Err("剪贴板内容为空".into());
    }
    if data.text.encode_utf16().count() > 1_000_000 || data.html.len() > MAX_HTML {
        return Err("剪贴板文本或富文本长度超限".into());
    }
    if data.image.len() > MAX_IMAGE {
        return Err("剪贴板图片过大".into());
    }
    if data.files.len() > 1000
        || data
            .files
            .iter()
            .any(|s| s.is_empty() || s.contains(['\r', '\n', '\0']))
        || data
            .files
            .iter()
            .map(|s| s.encode_utf16().count())
            .sum::<usize>()
            > 4_000_000
    {
        return Err("剪贴板文件列表无效或超限".into());
    }
    if data.formats.len() > 64
        || data.formats.keys().any(|name| {
            name.is_empty()
                || name.encode_utf16().count() > 512
                || name.chars().any(char::is_control)
        })
        || data.formats.values().map(Vec::len).sum::<usize>() > MAX_FORMAT_BYTES
    {
        return Err("剪贴板附加格式无效或超限".into());
    }
    Ok(())
}

// Hash distinct fields and their lengths. Flags are metadata, so copying
// identical content marked sensitive can promote an existing record.
pub(super) fn digest(data: &Payload) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    let mut field = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    field(data.text.as_bytes());
    field(&data.html);
    field(&data.image);
    field(&(data.files.len() as u64).to_le_bytes());
    for path in &data.files {
        field(path.as_bytes());
    }
    for (name, bytes) in &data.formats {
        field(name.as_bytes());
        field(bytes);
    }
    *hash.finalize().as_bytes()
}

fn decode(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_IMAGE as u64);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|_| "图片不可读或尺寸超限")?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || w > MAX_SIDE
        || h > MAX_SIDE
        || u64::from(w) * u64::from(h) * 4 > MAX_IMAGE as u64
        || decoder.total_bytes() > MAX_IMAGE as u64
    {
        return Err("图片尺寸超限".into());
    }
    DynamicImage::from_decoder(decoder).map_err(|_| "图片解码失败".into())
}

fn png(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|_| "图片编码失败")?;
    Ok(bytes.into_inner())
}

pub(super) fn thumbnail(bytes: &[u8]) -> Result<Thumbnail, String> {
    scale(decode(bytes, ImageFormat::Png)?)
}

pub(super) fn scale(image: DynamicImage) -> Result<Thumbnail, String> {
    let (width, height) = (image.width(), image.height());
    // Match the 222×103 Cover frame in ui/clipboard/card.rs. Crop first:
    // fitting a scrolling screenshot to the thumbnail height would throw
    // away most of the visible text before the card enlarged it again.
    let (w, h) = if width * 103 <= height * 222 {
        (width, ((width * 103 + 111) / 222).max(1))
    } else {
        (((height * 222 + 51) / 103).max(1), height)
    };
    let crop = if (w, h) == (width, height) {
        image
    } else {
        let region = image.crop_imm((width - w) / 2, ((height - h) * 46 + 50) / 100, w, h);
        drop(image);
        region
    };
    let small = if w > 333 || h > 155 {
        crop.resize_exact(333, 155, image::imageops::FilterType::Triangle)
    } else {
        crop
    };
    // Store at most four bytes per pixel even for 16-bit source images.
    let preview = if small.color().has_alpha() {
        DynamicImage::ImageRgba8(small.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(small.into_rgb8())
    };
    Ok(Thumbnail {
        width,
        height,
        png: png(&preview)?,
    })
}

#[cfg(test)]
#[test]
#[ignore = "Release only: compare both paths on a synthetic 3840x2160 image"]
fn clipboard_perf_4k_reuse() {
    use std::time::Instant;
    let pixels = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(3840, 2160, |x, y| {
        image::Rgba([(x / 16) as u8, (y / 9) as u8, (x * y / 100) as u8, 255])
    }));
    let bytes = png(&pixels).unwrap();
    let mut old = Vec::new();
    let mut new = Vec::new();
    for trial in 0..9 {
        let start = Instant::now();
        let fallback = thumbnail(&bytes).unwrap();
        let full = start.elapsed();
        // Capture transfers ownership of its decoded image; cloning here
        // only restores the test input for the next iteration.
        let input = pixels.clone();
        let start = Instant::now();
        let reused = scale(input).unwrap();
        let direct = start.elapsed();
        assert_eq!(fallback.png, reused.png);
        if trial >= 2 {
            old.push(full.as_micros());
            new.push(direct.as_micros());
        }
    }
    old.sort_unstable();
    new.sort_unstable();
    println!(
        "4K png_bytes={} decode_and_scale_median_us={} reuse_and_scale_median_us={}",
        bytes.len(),
        old[3],
        new[3]
    );
}
