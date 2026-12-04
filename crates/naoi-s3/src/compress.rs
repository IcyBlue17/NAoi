use std::io::Cursor;

use anyhow::{Context, Result};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};
use image_webp::{ColorType as WebpColorType, EncoderParams, WebPEncoder};

use crate::config::normalize_extension;

/// Options controlling resizing and WebP conversion prior to upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageProcessOptions {
    pub compress_webp: bool,
    pub max_edge_px: u32,
    pub webp_quality: u8,
}

impl Default for ImageProcessOptions {
    fn default() -> Self {
        Self {
            compress_webp: true,
            max_edge_px: 1920,
            webp_quality: 85,
        }
    }
}

/// Output of image processing ready for storage or S3 upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessedImage {
    pub bytes: Vec<u8>,
    pub extension: String,
    pub content_type: String,
    pub width: u32,
    pub height: u32,
    pub was_resized: bool,
    pub was_converted: bool,
}

/// Processes `bytes` (PNG, JPEG, GIF, WebP):
/// - Resizes preserving aspect ratio when `max(width, height) > max_edge_px`.
/// - Encodes to WebP via pure-Rust `image-webp` when `compress_webp` is enabled.
/// - Preserves original bytes when `compress_webp` is disabled (and no resize needed)
///   or when the format is unsupported for re-encoding.
pub fn process_image(
    bytes: &[u8],
    original_ext: &str,
    options: &ImageProcessOptions,
) -> Result<ProcessedImage> {
    let clean_ext = normalize_extension(original_ext);

    let guessed = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("failed to probe image format")?;
    let detected_format = guessed
        .format()
        .or_else(|| ImageFormat::from_extension(&clean_ext));

    let Some(fmt) = detected_format else {
        return Ok(passthrough_image(bytes, &clean_ext, 0, 0));
    };

    if !matches!(
        fmt,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return Ok(passthrough_image(bytes, &clean_ext, 0, 0));
    }

    let dim_reader = if guessed.format().is_some() {
        guessed
    } else {
        let mut r = ImageReader::new(Cursor::new(bytes));
        r.set_format(fmt);
        r
    };

    let (orig_w, orig_h) = dim_reader
        .into_dimensions()
        .context("failed to read image dimensions")?;
    let needs_resize = options.max_edge_px > 0 && orig_w.max(orig_h) > options.max_edge_px;

    if !options.compress_webp && !needs_resize {
        let out_ext = if clean_ext.is_empty() {
            format_extension(fmt).to_string()
        } else {
            clean_ext
        };
        return Ok(passthrough_image(bytes, &out_ext, orig_w, orig_h));
    }

    if options.compress_webp && fmt == ImageFormat::WebP && !needs_resize {
        return Ok(ProcessedImage {
            bytes: bytes.to_vec(),
            extension: "webp".to_string(),
            content_type: "image/webp".to_string(),
            width: orig_w,
            height: orig_h,
            was_resized: false,
            was_converted: false,
        });
    }

    let mut dec_reader = ImageReader::new(Cursor::new(bytes));
    dec_reader.set_format(fmt);
    let mut img = dec_reader.decode().context("failed to decode image")?;

    let mut was_resized = false;
    if options.max_edge_px > 0 && img.width().max(img.height()) > options.max_edge_px {
        img = img.resize(
            options.max_edge_px,
            options.max_edge_px,
            FilterType::Lanczos3,
        );
        was_resized = true;
    }

    let width = img.width();
    let height = img.height();

    if options.compress_webp {
        let webp_bytes = encode_webp(&img, options.webp_quality)?;
        return Ok(ProcessedImage {
            bytes: webp_bytes,
            extension: "webp".to_string(),
            content_type: "image/webp".to_string(),
            width,
            height,
            was_resized,
            was_converted: fmt != ImageFormat::WebP,
        });
    }

    let encoded = encode_native_format(&img, fmt)?;
    let out_ext = if clean_ext.is_empty() {
        format_extension(fmt).to_string()
    } else {
        clean_ext
    };
    let content_type = mime_for_extension(&out_ext).to_string();

    Ok(ProcessedImage {
        bytes: encoded,
        extension: out_ext,
        content_type,
        width,
        height,
        was_resized,
        was_converted: false,
    })
}

fn passthrough_image(bytes: &[u8], ext: &str, width: u32, height: u32) -> ProcessedImage {
    let ext_owned = normalize_extension(ext);
    let content_type = mime_for_extension(&ext_owned).to_string();
    ProcessedImage {
        bytes: bytes.to_vec(),
        extension: ext_owned,
        content_type,
        width,
        height,
        was_resized: false,
        was_converted: false,
    }
}

fn encode_webp(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut encoder = WebPEncoder::new(&mut output);
    let mut params = EncoderParams::default();
    params.use_lossy = true;
    params.lossy_quality = quality.clamp(1, 100);
    encoder.set_params(params);

    match img {
        DynamicImage::ImageLuma8(buf) => {
            encoder
                .encode(buf.as_raw(), buf.width(), buf.height(), WebpColorType::L8)
                .context("failed to encode L8 WebP")?;
        }
        DynamicImage::ImageLumaA8(buf) => {
            encoder
                .encode(buf.as_raw(), buf.width(), buf.height(), WebpColorType::La8)
                .context("failed to encode La8 WebP")?;
        }
        DynamicImage::ImageRgb8(buf) => {
            encoder
                .encode(buf.as_raw(), buf.width(), buf.height(), WebpColorType::Rgb8)
                .context("failed to encode Rgb8 WebP")?;
        }
        DynamicImage::ImageRgba8(buf) => {
            encoder
                .encode(
                    buf.as_raw(),
                    buf.width(),
                    buf.height(),
                    WebpColorType::Rgba8,
                )
                .context("failed to encode Rgba8 WebP")?;
        }
        other => {
            if other.color().has_alpha() {
                let rgba = other.to_rgba8();
                encoder
                    .encode(
                        rgba.as_raw(),
                        rgba.width(),
                        rgba.height(),
                        WebpColorType::Rgba8,
                    )
                    .context("failed to encode converted Rgba8 WebP")?;
            } else {
                let rgb = other.to_rgb8();
                encoder
                    .encode(
                        rgb.as_raw(),
                        rgb.width(),
                        rgb.height(),
                        WebpColorType::Rgb8,
                    )
                    .context("failed to encode converted Rgb8 WebP")?;
            }
        }
    }

    Ok(output)
}

fn encode_native_format(img: &DynamicImage, fmt: ImageFormat) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match fmt {
        ImageFormat::Jpeg => {
            let rgb = img.to_rgb8();
            DynamicImage::ImageRgb8(rgb)
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
                .context("failed to encode JPEG")?;
        }
        ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP => {
            img.write_to(&mut Cursor::new(&mut out), fmt)
                .with_context(|| format!("failed to encode {fmt:?}"))?;
        }
        other => {
            anyhow::bail!("unsupported native encode format: {other:?}");
        }
    }
    Ok(out)
}

fn format_extension(fmt: ImageFormat) -> &'static str {
    match fmt {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        _ => "bin",
    }
}

/// Returns the MIME content-type for a normalized image file extension.
pub fn mime_for_extension(ext: &str) -> &'static str {
    match ext.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
        "webp" => "image/webp",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}
