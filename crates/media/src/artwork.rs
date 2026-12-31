use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};
use serde::{Deserialize, Serialize};

use crate::error::MediaError;
use crate::hash::hash_bytes_blake3;
use crate::tags::mime_type_for_extension;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredArtwork {
    pub content_hash: String,
    pub mime_type: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub relative_path: String,
}

/// Deduplicates and stores artwork bytes under `<artwork_dir>/<prefix2>/<hash>.<ext>` using
/// an atomic rename.
pub fn store_artwork(
    artwork_dir: &Path,
    data: &[u8],
    mime_hint: Option<&str>,
) -> Result<StoredArtwork, MediaError> {
    if data.is_empty() {
        return Err(MediaError::Image("artwork data is empty".into()));
    }

    let content_hash = hash_bytes_blake3(data);
    let (ext, mime_type) = detect_image_format(data, mime_hint)?;

    let (width, height) = match image::load_from_memory(data) {
        Ok(img) => (Some(i64::from(img.width())), Some(i64::from(img.height()))),
        Err(_) => (None, None),
    };

    let prefix = &content_hash[..2];
    let file_name = format!("{content_hash}.{ext}");
    let relative_path = format!("{prefix}/{file_name}");
    let subdir = artwork_dir.join(prefix);
    let dest_path = subdir.join(&file_name);

    if !dest_path.exists() {
        fs::create_dir_all(&subdir)?;
        write_file_atomic(&dest_path, data)?;
    }

    Ok(StoredArtwork {
        content_hash,
        mime_type: mime_type.to_string(),
        width,
        height,
        relative_path,
    })
}

/// Loads stored artwork, optionally resizing it to fit within `max_size x max_size` pixels
/// (preserving aspect ratio) and caching the JPEG result under `<artwork_dir>/resized/`.
pub fn load_artwork_resized(
    artwork_dir: &Path,
    relative_path: &str,
    max_size: Option<u32>,
) -> Result<(Vec<u8>, String), MediaError> {
    let safe_rel = sanitize_relative_path(relative_path)?;
    let orig_path = artwork_dir.join(&safe_rel);

    let Some(size) = max_size.filter(|&sz| sz > 0) else {
        let bytes = fs::read(&orig_path)?;
        let mime = orig_path
            .extension()
            .and_then(|e| e.to_str())
            .map(mime_type_for_extension)
            .filter(|&m| m != "application/octet-stream")
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                detect_image_format(&bytes, None)
                    .map(|(_, m)| m.to_string())
                    .unwrap_or_else(|_| "image/jpeg".to_string())
            });
        return Ok((bytes, mime));
    };

    let sanitized_name = sanitize_cache_key(relative_path);
    let cache_dir = artwork_dir.join("resized");
    let cache_path = cache_dir.join(format!("{sanitized_name}_{size}.jpg"));

    if cache_path.exists() {
        let cached = fs::read(&cache_path)?;
        return Ok((cached, "image/jpeg".to_string()));
    }

    let orig_bytes = fs::read(&orig_path)?;
    let img = image::load_from_memory(&orig_bytes)
        .map_err(|e| MediaError::Image(format!("failed to decode artwork: {e}")))?;

    let resized = if img.width() > size || img.height() > size {
        img.resize(size, size, FilterType::Lanczos3)
    } else {
        img
    };

    let rgb = resized.to_rgb8();
    let mut encoded = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut encoded, 85);
    DynamicImage::ImageRgb8(rgb)
        .write_with_encoder(encoder)
        .map_err(|e| MediaError::Image(format!("failed to encode resized jpeg: {e}")))?;

    fs::create_dir_all(&cache_dir)?;
    write_file_atomic(&cache_path, &encoded)?;

    Ok((encoded, "image/jpeg".to_string()))
}

fn detect_image_format(
    data: &[u8],
    mime_hint: Option<&str>,
) -> Result<(&'static str, &'static str), MediaError> {
    if let Ok(format) = image::guess_format(data) {
        match format {
            ImageFormat::Jpeg => return Ok(("jpg", "image/jpeg")),
            ImageFormat::Png => return Ok(("png", "image/png")),
            ImageFormat::WebP => return Ok(("webp", "image/webp")),
            ImageFormat::Gif => return Ok(("gif", "image/gif")),
            _ => {}
        }
    }

    if let Some(hint) = mime_hint {
        let normalized = hint
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match normalized.as_str() {
            "image/jpeg" | "image/jpg" => return Ok(("jpg", "image/jpeg")),
            "image/png" => return Ok(("png", "image/png")),
            "image/webp" => return Ok(("webp", "image/webp")),
            "image/gif" => return Ok(("gif", "image/gif")),
            _ => {}
        }
    }

    Err(MediaError::Image("unsupported or unrecognized image format".into()))
}

fn sanitize_relative_path(relative_path: &str) -> Result<PathBuf, MediaError> {
    let path = Path::new(relative_path);
    let mut clean = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            _ => return Err(MediaError::Image("invalid artwork relative path".into())),
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(MediaError::Image("empty artwork relative path".into()));
    }

    Ok(clean)
}

fn sanitize_cache_key(relative_path: &str) -> String {
    relative_path
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn write_file_atomic(dest: &Path, data: &[u8]) -> Result<(), MediaError> {
    let parent = dest
        .parent()
        .ok_or_else(|| MediaError::Image("artwork destination has no parent directory".into()))?;
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artwork");
    let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{unique}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(MediaError::Io(err));
    }

    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(MediaError::Io(err));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageBuffer, Rgb};

    use super::*;
    use crate::test_util::TestTempDir;

    fn sample_png(width: u32, height: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode sample png");
        bytes
    }

    #[test]
    fn stores_deduplicates_and_resizes_artwork() {
        let dir = TestTempDir::new("artwork");
        let png = sample_png(200, 100);

        let stored = store_artwork(dir.path(), &png, None).expect("store png");
        assert_eq!(stored.mime_type, "image/png");
        assert_eq!(stored.width, Some(200));
        assert_eq!(stored.height, Some(100));
        assert!(stored.relative_path.starts_with(&stored.content_hash[..2]));
        assert!(stored.relative_path.ends_with(".png"));
        assert!(dir.path().join(&stored.relative_path).exists());

        // Deduplicated repeat store succeeds and yields identical metadata.
        let stored_again = store_artwork(dir.path(), &png, Some("image/png")).expect("store again");
        assert_eq!(stored, stored_again);

        // Original load without resize returns original bytes and PNG MIME type.
        let (orig_bytes, orig_mime) =
            load_artwork_resized(dir.path(), &stored.relative_path, None).expect("load original");
        assert_eq!(orig_bytes, png);
        assert_eq!(orig_mime, "image/png");

        // Resized load produces a 64x32 JPEG and caches it under resized/.
        let (resized_bytes, resized_mime) =
            load_artwork_resized(dir.path(), &stored.relative_path, Some(64)).expect("load resized");
        assert_eq!(resized_mime, "image/jpeg");

        let decoded = image::load_from_memory(&resized_bytes).expect("decode resized jpeg");
        assert_eq!(decoded.width(), 64);
        assert_eq!(decoded.height(), 32);

        let cache_name = format!("{}_64.jpg", sanitize_cache_key(&stored.relative_path));
        let cache_path = dir.path().join("resized").join(cache_name);
        assert!(cache_path.exists());

        // Second call hits the cached JPEG.
        let (cached_bytes, cached_mime) =
            load_artwork_resized(dir.path(), &stored.relative_path, Some(64)).expect("load cached");
        assert_eq!(cached_mime, "image/jpeg");
        assert_eq!(cached_bytes, resized_bytes);
    }

    #[test]
    fn rejects_path_traversal_on_load() {
        let dir = TestTempDir::new("artwork-traversal");
        let err = load_artwork_resized(dir.path(), "../escape.png", None).unwrap_err();
        assert!(matches!(err, MediaError::Image(_)));
    }
}
