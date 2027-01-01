use crate::error::AppError;
use crate::security::path_guard::{part_path_for, resolve_unique_destination, AfcScope};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageReader, RgbImage};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tracing::warn;

/// Upper bound on input size accepted for automatic HEIC/HEIF/AVIF -> JPG conversion (80 MiB).
pub const MAX_CONVERT_INPUT_BYTES: u64 = 80 * 1024 * 1024;
/// Upper bound on input size accepted for USB image preview generation (60 MiB).
pub const MAX_PREVIEW_FILE_BYTES: u64 = 60 * 1024 * 1024;
/// Maximum number of rendered previews kept in memory.
pub const MAX_PREVIEW_CACHE_ENTRIES: usize = 160;
/// Maximum concurrent USB preview reads so active transfers and `usbmuxd` stay responsive.
pub const MAX_CONCURRENT_USB_PREVIEWS: usize = 2;

const MAX_DECODE_PIXELS: u64 = 100_000_000;
const MAX_CONVERT_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PREVIEW_MEMORY_BYTES: u64 = 256 * 1024 * 1024;
const CONVERT_JPEG_QUALITY: u8 = 92;
const THUMB_JPEG_QUALITY: u8 = 78;
const LARGE_JPEG_QUALITY: u8 = 88;
const THUMB_BUCKET_THRESHOLD: u32 = 360;
const THUMB_BUCKET_DIM: u32 = 280;
const LARGE_BUCKET_DIM: u32 = 1400;

/// Metadata for an incoming HEIC/HEIF/AVIF file automatically converted to JPEG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedFile {
    pub final_path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
    pub source_format: String,
}

/// Base64 JPEG preview payload returned to the desktop UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResult {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
}

/// Composite lookup key for cached USB image previews.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreviewCacheKey {
    pub device_id: String,
    pub scope_key: String,
    pub remote_path: String,
    pub bucket: u32,
}

struct PreviewCacheInner {
    entries: HashMap<PreviewCacheKey, PreviewResult>,
    order: VecDeque<PreviewCacheKey>,
    max_entries: usize,
}

/// Thread-safe bounded LRU preview cache paired with a concurrency semaphore for USB reads.
pub struct PreviewCache {
    inner: Mutex<PreviewCacheInner>,
    pub semaphore: Arc<Semaphore>,
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewCache {
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(MAX_PREVIEW_CACHE_ENTRIES)
    }

    #[must_use]
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            inner: Mutex::new(PreviewCacheInner {
                entries: HashMap::with_capacity(max_entries.min(MAX_PREVIEW_CACHE_ENTRIES)),
                order: VecDeque::with_capacity(max_entries.min(MAX_PREVIEW_CACHE_ENTRIES)),
                max_entries: max_entries.max(1),
            }),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_USB_PREVIEWS)),
        }
    }

    /// Maps an arbitrary requested max dimension to one of two canonical cache buckets.
    #[must_use]
    pub fn bucket_for(max_dim: u32) -> u32 {
        if max_dim <= THUMB_BUCKET_THRESHOLD {
            THUMB_BUCKET_DIM
        } else {
            LARGE_BUCKET_DIM
        }
    }

    /// Stable cache key segment for an [`AfcScope`].
    #[must_use]
    pub fn scope_key(scope: &AfcScope) -> String {
        match scope {
            AfcScope::Media => "media".to_string(),
            AfcScope::AppDocuments { bundle_id } => format!("app:{bundle_id}"),
        }
    }

    /// Acquires one bounded USB preview permit.
    pub async fn acquire_permit(&self) -> Result<OwnedSemaphorePermit, AppError> {
        self.semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| AppError::Internal("preview semaphore closed".to_string()))
    }

    /// Fetches a cached preview and marks it as most recently used.
    pub async fn get(&self, key: &PreviewCacheKey) -> Option<PreviewResult> {
        let mut guard = self.inner.lock().await;
        let value = guard.entries.get(key)?.clone();
        if let Some(pos) = guard.order.iter().position(|existing| existing == key) {
            if let Some(moved) = guard.order.remove(pos) {
                guard.order.push_back(moved);
            }
        }
        Some(value)
    }

    /// Inserts or refreshes a cached preview, evicting the least recently used entry if full.
    pub async fn insert(&self, key: PreviewCacheKey, value: PreviewResult) {
        let mut guard = self.inner.lock().await;
        if guard.entries.contains_key(&key) {
            if let Some(pos) = guard.order.iter().position(|existing| existing == &key) {
                let _ = guard.order.remove(pos);
            }
        } else if guard.entries.len() >= guard.max_entries {
            if let Some(oldest) = guard.order.pop_front() {
                guard.entries.remove(&oldest);
            }
        }
        guard.order.push_back(key.clone());
        guard.entries.insert(key, value);
    }

    #[cfg(test)]
    async fn len(&self) -> usize {
        self.inner.lock().await.entries.len()
    }
}

/// Returns `true` for Apple/modern container formats automatically convertible to JPEG
/// (`.heic`, `.heif`, `.avif`, case-insensitive).
#[must_use]
pub fn is_convertible_to_jpg(filename: &str) -> bool {
    extension_lower(filename).is_some_and(|ext| matches!(ext.as_str(), "heic" | "heif" | "avif"))
}

/// Returns `true` for image formats supported by BanDrop's preview renderer.
#[must_use]
pub fn is_previewable_image(filename: &str) -> bool {
    extension_lower(filename).is_some_and(|ext| {
        matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif"
        )
    })
}

/// Returns a short uppercase display label for an image filename (e.g., `"HEIC"`, `"JPG"`, `"PNG"`).
#[must_use]
pub fn format_label(filename: &str) -> String {
    match extension_lower(filename).as_deref() {
        Some("jpg" | "jpeg") => "JPG".to_string(),
        Some("heic") => "HEIC".to_string(),
        Some("heif") => "HEIF".to_string(),
        Some("avif") => "AVIF".to_string(),
        Some("png") => "PNG".to_string(),
        Some("webp") => "WEBP".to_string(),
        Some("gif") => "GIF".to_string(),
        Some("bmp") => "BMP".to_string(),
        Some(other) => other.to_ascii_uppercase(),
        None => "IMAGE".to_string(),
    }
}

fn extension_lower(filename: &str) -> Option<String> {
    Path::new(filename.trim())
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
        .map(str::to_ascii_lowercase)
}

/// Automatically converts a newly received `.heic` / `.heif` / `.avif` file on disk to `.jpg`.
///
/// Guarantees zero data loss: the JPEG is written to a `.part` file with `create_new(true)`,
/// flushed, synced, and atomically renamed into place BEFORE `original_path` is removed.
/// On any failure, partial files are cleaned up and `original_path` remains untouched.
pub async fn convert_file_to_jpg_if_needed(
    original_path: &Path,
) -> Result<Option<ConvertedFile>, AppError> {
    let Some(orig_name) = original_path.file_name().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    if !is_convertible_to_jpg(orig_name) {
        return Ok(None);
    }

    let source_format = format_label(orig_name);
    let parent = original_path
        .parent()
        .ok_or(AppError::UnsupportedPath)?
        .to_path_buf();
    let stem = Path::new(orig_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or(AppError::UnsupportedPath)?;
    let raw_jpg_name = format!("{stem}.jpg");
    let orig_owned = original_path.to_path_buf();

    tokio::task::spawn_blocking(move || {
        convert_file_to_jpg_blocking(&orig_owned, &parent, &raw_jpg_name, source_format)
    })
    .await
    .map_err(|e| AppError::Internal(format!("image conversion task failed: {e}")))?
}

struct PartCleanupGuard {
    path: PathBuf,
    active: bool,
}

impl PartCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for PartCleanupGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn convert_file_to_jpg_blocking(
    original_path: &Path,
    parent: &Path,
    raw_jpg_name: &str,
    source_format: String,
) -> Result<Option<ConvertedFile>, AppError> {
    let meta = std::fs::metadata(original_path).map_err(|e| AppError::from_io_error(&e))?;
    if meta.len() == 0 || meta.len() > MAX_CONVERT_INPUT_BYTES {
        return Err(AppError::Io(
            "image exceeds automatic conversion size limit".to_string(),
        ));
    }

    let bytes = std::fs::read(original_path).map_err(|e| AppError::from_io_error(&e))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_CONVERT_INPUT_BYTES {
        return Err(AppError::Io(
            "image exceeds automatic conversion size limit".to_string(),
        ));
    }

    let decode_opts = heifer::Options::new()
        .with_max_pixels(MAX_DECODE_PIXELS)
        .with_max_memory_bytes(MAX_CONVERT_MEMORY_BYTES)
        .with_fallback_to_coded_color(true);
    let decoded = heifer::decode_srgb_rgba8(&bytes, &decode_opts)
        .map_err(|e| AppError::Io(format!("failed to decode {source_format} image: {e}")))?;

    if decoded.width == 0 || decoded.height == 0 {
        return Err(AppError::Io(
            "decoded image has zero dimensions".to_string(),
        ));
    }

    let expected_len = (decoded.width as usize)
        .checked_mul(decoded.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| AppError::Io("decoded image dimensions overflow".to_string()))?;
    if decoded.data.len() != expected_len {
        return Err(AppError::Io(
            "decoded image buffer size mismatch".to_string(),
        ));
    }

    let rgb = rgba8_to_rgb8_on_white(&decoded.data, decoded.has_alpha);

    let (jpg_path, part_path, file) = open_unique_part_file(parent, raw_jpg_name)?;
    let mut cleanup = PartCleanupGuard::new(part_path.clone());

    {
        let mut writer = BufWriter::new(file);
        let mut encoder = JpegEncoder::new_with_quality(&mut writer, CONVERT_JPEG_QUALITY);
        encoder
            .encode(&rgb, decoded.width, decoded.height, ExtendedColorType::Rgb8)
            .map_err(|e| AppError::Io(format!("JPEG encoding failed: {e}")))?;
        writer.flush().map_err(|e| AppError::from_io_error(&e))?;
        let inner_file = writer
            .into_inner()
            .map_err(|e| AppError::from_io_error(e.error()))?;
        inner_file
            .sync_all()
            .map_err(|e| AppError::from_io_error(&e))?;
    }

    std::fs::rename(&part_path, &jpg_path).map_err(|e| AppError::from_io_error(&e))?;
    cleanup.disarm();

    // Only delete the original file after the converted JPEG is safely renamed in place.
    if let Err(err) = std::fs::remove_file(original_path) {
        warn!(
            error_kind = ?err.kind(),
            "converted JPEG saved but original file could not be removed"
        );
    }

    let size_bytes = std::fs::metadata(&jpg_path)
        .map_err(|e| AppError::from_io_error(&e))?
        .len();
    let file_name = jpg_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(AppError::UnsupportedPath)?
        .to_string();

    Ok(Some(ConvertedFile {
        final_path: jpg_path,
        file_name,
        size_bytes,
        source_format,
    }))
}

fn open_unique_part_file(
    parent: &Path,
    raw_jpg_name: &str,
) -> Result<(PathBuf, PathBuf, std::fs::File), AppError> {
    for _ in 0..8 {
        let jpg_path = resolve_unique_destination(parent, raw_jpg_name)?;
        let part_path = part_path_for(&jpg_path);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)
        {
            Ok(file) => return Ok((jpg_path, part_path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(AppError::from_io_error(&err)),
        }
    }
    Err(AppError::Io(
        "could not allocate unique JPEG destination file".to_string(),
    ))
}

/// Decodes raw image bytes and renders a downscaled JPEG data URL fitting within `max_dim`.
pub fn render_image_preview_from_bytes(
    filename: &str,
    bytes: &[u8],
    max_dim: u32,
) -> Result<PreviewResult, AppError> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_PREVIEW_FILE_BYTES {
        return Err(AppError::Io("image exceeds preview size limit".to_string()));
    }
    if !is_previewable_image(filename) {
        return Err(AppError::UnsupportedPath);
    }

    let effective_max = max_dim.clamp(16, 2400);
    let format = format_label(filename);

    let (rgb, width, height) = if is_convertible_to_jpg(filename) {
        decode_heif_preview_rgb8(bytes, effective_max)?
    } else {
        decode_standard_preview_rgb8(bytes, effective_max)?
    };

    let quality = if effective_max <= THUMB_BUCKET_THRESHOLD {
        THUMB_JPEG_QUALITY
    } else {
        LARGE_JPEG_QUALITY
    };

    let mut jpeg_buf = Vec::with_capacity(16 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_buf, quality);
    encoder
        .encode(&rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|e| AppError::Io(format!("preview JPEG encoding failed: {e}")))?;

    let b64 = BASE64_STANDARD.encode(&jpeg_buf);
    Ok(PreviewResult {
        data_url: format!("data:image/jpeg;base64,{b64}"),
        width,
        height,
        format,
    })
}

fn decode_heif_preview_rgb8(bytes: &[u8], max_dim: u32) -> Result<(Vec<u8>, u32, u32), AppError> {
    let decode_opts = heifer::Options::new()
        .with_max_pixels(MAX_DECODE_PIXELS)
        .with_max_memory_bytes(MAX_PREVIEW_MEMORY_BYTES)
        .with_fallback_to_coded_color(true);

    if max_dim <= THUMB_BUCKET_THRESHOLD {
        if let Ok(Some(thumb)) = heifer::decode_thumbnail_srgb_rgba8(bytes, &decode_opts) {
            if thumb.width > 0 && thumb.height > 0 {
                return heifer_rgba8_to_fitted_rgb8(&thumb, max_dim);
            }
        }
    }

    let preview_opts =
        heifer::PreviewOptions::new(max_dim, max_dim).with_decode_options(decode_opts);
    let decoded = heifer::decode_preview_rgba8(bytes, &preview_opts)
        .map_err(|e| AppError::Io(format!("failed to decode HEIF preview: {e}")))?;

    if decoded.width == 0 || decoded.height == 0 {
        return Err(AppError::Io(
            "decoded preview has zero dimensions".to_string(),
        ));
    }
    heifer_rgba8_to_fitted_rgb8(&decoded, max_dim)
}

fn heifer_rgba8_to_fitted_rgb8(
    image: &heifer::Image<u8>,
    max_dim: u32,
) -> Result<(Vec<u8>, u32, u32), AppError> {
    let expected_len = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| AppError::Io("decoded preview dimensions overflow".to_string()))?;
    if image.data.len() != expected_len {
        return Err(AppError::Io(
            "decoded preview buffer size mismatch".to_string(),
        ));
    }

    let rgb = rgba8_to_rgb8_on_white(&image.data, image.has_alpha);
    if image.width <= max_dim && image.height <= max_dim {
        return Ok((rgb, image.width, image.height));
    }

    let rgb_img = RgbImage::from_raw(image.width, image.height, rgb)
        .ok_or_else(|| AppError::Io("failed to assemble preview image".to_string()))?;
    let resized = DynamicImage::ImageRgb8(rgb_img)
        .thumbnail(max_dim, max_dim)
        .into_rgb8();
    let (w, h) = resized.dimensions();
    Ok((resized.into_raw(), w, h))
}

fn decode_standard_preview_rgb8(
    bytes: &[u8],
    max_dim: u32,
) -> Result<(Vec<u8>, u32, u32), AppError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| AppError::from_io_error(&e))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| AppError::Io(format!("failed to read image format: {e}")))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|e| AppError::Io(format!("failed to decode image: {e}")))?;
    img.apply_orientation(orientation);

    let fitted = if img.width() > max_dim || img.height() > max_dim {
        img.thumbnail(max_dim, max_dim)
    } else {
        img
    };

    let (w, h) = (fitted.width(), fitted.height());
    if w == 0 || h == 0 {
        return Err(AppError::Io(
            "decoded image has zero dimensions".to_string(),
        ));
    }

    let rgb = if fitted.color().has_alpha() {
        let rgba = fitted.into_rgba8();
        rgba8_to_rgb8_on_white(&rgba.into_raw(), true)
    } else {
        fitted.into_rgb8().into_raw()
    };
    Ok((rgb, w, h))
}

fn rgba8_to_rgb8_on_white(rgba: &[u8], has_alpha: bool) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    let (pixels, _remainder) = rgba.as_chunks::<4>();
    if !has_alpha {
        for px in pixels {
            rgb.extend_from_slice(&px[..3]);
        }
        return rgb;
    }

    for px in pixels {
        let alpha = u16::from(px[3]);
        if alpha == 255 {
            rgb.extend_from_slice(&px[..3]);
        } else {
            let inv = 255 - alpha;
            rgb.push(((u16::from(px[0]) * alpha + 255 * inv + 127) / 255) as u8);
            rgb.push(((u16::from(px[1]) * alpha + 255 * inv + 127) / 255) as u8);
            rgb.push(((u16::from(px[2]) * alpha + 255 * inv + 127) / 255) as u8);
        }
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};

    fn sample_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut img = RgbaImage::new(width, height);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgba([(x % 256) as u8, (y % 256) as u8, 180, 200]);
        }
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn sample_jpeg_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut img = RgbImage::new(width, height);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([(x % 256) as u8, (y % 256) as u8, 64]);
        }
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut out, ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn classifies_convertible_and_previewable_extensions_case_insensitively() {
        for name in ["IMG_001.HEIC", "photo.heic", "shot.HEIF", "pic.AvIf"] {
            assert!(is_convertible_to_jpg(name), "expected convertible: {name}");
            assert!(is_previewable_image(name), "expected previewable: {name}");
        }
        for name in [
            "photo.jpg",
            "photo.JPEG",
            "graphic.PNG",
            "anim.webp",
            "loop.gif",
            "raw.bmp",
        ] {
            assert!(
                !is_convertible_to_jpg(name),
                "unexpected convertible: {name}"
            );
            assert!(is_previewable_image(name), "expected previewable: {name}");
        }
        for name in ["clip.mov", "video.mp4", "doc.pdf", "README", "archive.zip"] {
            assert!(!is_convertible_to_jpg(name));
            assert!(!is_previewable_image(name));
        }

        assert_eq!(format_label("IMG_001.HEIC"), "HEIC");
        assert_eq!(format_label("IMG_002.heif"), "HEIF");
        assert_eq!(format_label("IMG_003.avif"), "AVIF");
        assert_eq!(format_label("IMG_004.jpeg"), "JPG");
        assert_eq!(format_label("IMG_005.PNG"), "PNG");
        assert_eq!(format_label("IMG_006.webp"), "WEBP");
    }

    #[test]
    fn renders_jpeg_and_png_previews_with_aspect_ratio_preservation_and_no_upscale() {
        let png = sample_png_bytes(400, 200);
        let scaled = render_image_preview_from_bytes("banner.png", &png, 100).unwrap();
        assert!(scaled.data_url.starts_with("data:image/jpeg;base64,"));
        assert_eq!(scaled.width, 100);
        assert_eq!(scaled.height, 50);
        assert_eq!(scaled.format, "PNG");

        // Verify the base64 payload decodes to a valid JPEG matching reported dimensions.
        let b64 = scaled
            .data_url
            .strip_prefix("data:image/jpeg;base64,")
            .unwrap();
        let decoded_bytes = BASE64_STANDARD.decode(b64).unwrap();
        let decoded_img =
            image::load_from_memory_with_format(&decoded_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded_img.width(), decoded_img.height()), (100, 50));

        // Smaller image must not be upscaled.
        let small_jpg = sample_jpeg_bytes(60, 40);
        let unscaled = render_image_preview_from_bytes("tiny.jpeg", &small_jpg, 280).unwrap();
        assert_eq!((unscaled.width, unscaled.height), (60, 40));
        assert_eq!(unscaled.format, "JPG");

        // Non-previewable extension is rejected.
        assert_eq!(
            render_image_preview_from_bytes("clip.mov", &small_jpg, 280),
            Err(AppError::UnsupportedPath)
        );
    }

    #[tokio::test]
    async fn preview_cache_evicts_least_recently_used_entries_and_buckets_dimensions() {
        assert_eq!(PreviewCache::bucket_for(120), 280);
        assert_eq!(PreviewCache::bucket_for(360), 280);
        assert_eq!(PreviewCache::bucket_for(361), 1400);
        assert_eq!(PreviewCache::bucket_for(1400), 1400);

        let cache = PreviewCache::with_capacity(2);
        let k1 = PreviewCacheKey {
            device_id: "usb:1".to_string(),
            scope_key: "media".to_string(),
            remote_path: "/DCIM/100APPLE/IMG_1.JPG".to_string(),
            bucket: 280,
        };
        let k2 = PreviewCacheKey {
            remote_path: "/DCIM/100APPLE/IMG_2.JPG".to_string(),
            ..k1.clone()
        };
        let k3 = PreviewCacheKey {
            remote_path: "/DCIM/100APPLE/IMG_3.JPG".to_string(),
            ..k1.clone()
        };
        let sample = PreviewResult {
            data_url: "data:image/jpeg;base64,AAAA".to_string(),
            width: 100,
            height: 75,
            format: "JPG".to_string(),
        };

        cache.insert(k1.clone(), sample.clone()).await;
        cache.insert(k2.clone(), sample.clone()).await;
        // Touch k1 so k2 becomes least recently used.
        assert!(cache.get(&k1).await.is_some());

        cache.insert(k3.clone(), sample).await;
        assert_eq!(cache.len().await, 2);
        assert!(cache.get(&k1).await.is_some());
        assert!(cache.get(&k2).await.is_none());
        assert!(cache.get(&k3).await.is_some());
    }

    #[tokio::test]
    async fn corrupt_heic_conversion_returns_error_and_leaves_original_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let orig = dir.path().join("IMG_BROKEN.HEIC");
        let corrupt_payload = b"not-a-valid-heic-stream";
        std::fs::write(&orig, corrupt_payload).unwrap();

        let res = convert_file_to_jpg_if_needed(&orig).await;
        assert!(res.is_err());

        // Zero-data-loss invariant: original file intact, no stray .jpg or .part left behind.
        assert!(orig.exists());
        assert_eq!(std::fs::read(&orig).unwrap(), corrupt_payload);
        assert!(!dir.path().join("IMG_BROKEN.jpg").exists());
        assert!(!dir.path().join("IMG_BROKEN.jpg.part").exists());

        // Non-convertible files are skipped cleanly with Ok(None).
        let regular_jpg = dir.path().join("regular.jpg");
        std::fs::write(&regular_jpg, b"jpeg-bytes").unwrap();
        assert_eq!(
            convert_file_to_jpg_if_needed(&regular_jpg).await.unwrap(),
            None
        );
    }

    #[test]
    fn corrupt_heic_preview_returns_io_error_cleanly() {
        let res = render_image_preview_from_bytes("broken.heic", b"corrupt-bytes", 280);
        assert!(matches!(res, Err(AppError::Io(_))));
    }

    #[test]
    fn flattens_transparent_rgba8_over_white_background() {
        // Transparent pixel -> white; opaque pixel -> unchanged; 50% black -> mid-grey.
        let rgba = [0, 0, 0, 0, 10, 20, 30, 255, 0, 0, 0, 128];
        let rgb = rgba8_to_rgb8_on_white(&rgba, true);
        assert_eq!(rgb, vec![255, 255, 255, 10, 20, 30, 127, 127, 127]);

        let opaque_only = rgba8_to_rgb8_on_white(&rgba, false);
        assert_eq!(opaque_only, vec![0, 0, 0, 10, 20, 30, 0, 0, 0]);
    }
}
