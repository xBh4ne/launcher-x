// SPDX-License-Identifier: GPL-3.0-or-later

//! Cover thumbnail cache for the grid and the list.
//!
//! Store covers are 600x900 (or larger) images. Handing the original to every
//! `GtkPicture` keeps one full size texture per tile: a few hundred games cost
//! hundreds of megabytes of RAM even when most tiles are off screen. Tiles
//! only need their display size, so covers are decoded once on a small worker
//! pool, scaled, and stored in the thumbnail cache. Subsequent starts load the
//! cached thumbnail directly.
//!
//! The originals are never modified: the editor and the cover picker still use
//! them, and a failed thumbnail falls back to loading the original.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;

use image::ImageFormat;
use image::codecs::jpeg::JpegEncoder;

use launcherx_core::util::fnv1a_hex;

use crate::jobs::{CoverTarget, Job};

const WORKERS: usize = 3;
const JPEG_QUALITY: u8 = 86;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct ThumbRequest {
    target: CoverTarget,
    generation: u64,
    source: PathBuf,
    width: u32,
    height: u32,
}

/// Handle to the thumbnail worker pool. Dropping it stops the workers.
pub struct ThumbPool {
    tx: Sender<ThumbRequest>,
}

impl ThumbPool {
    pub fn start(cache_dir: PathBuf, jobs: Sender<Job>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<ThumbRequest>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..WORKERS {
            let rx = rx.clone();
            let jobs = jobs.clone();
            let cache_dir = cache_dir.clone();
            std::thread::Builder::new()
                .name("launcherx-thumb".into())
                .spawn(move || {
                    loop {
                        let request = match rx.lock() {
                            Ok(guard) => guard.recv(),
                            Err(poison) => poison.into_inner().recv(),
                        };
                        let Ok(request) = request else {
                            // The UI dropped the pool: stop the worker.
                            return;
                        };
                        let (path, color) = ensure_thumbnail(
                            &cache_dir,
                            &request.source,
                            request.width,
                            request.height,
                        );
                        if path.is_none() {
                            tracing::debug!(
                                "thumbnail generation failed for {} (falling back to the original)",
                                request.source.display()
                            );
                        }
                        let _ = jobs.send(Job::CoverThumb {
                            target: request.target,
                            generation: request.generation,
                            path,
                            color,
                        });
                    }
                })
                .ok();
        }
        Self { tx }
    }

    pub fn request(
        &self,
        target: CoverTarget,
        generation: u64,
        source: &Path,
        width: u32,
        height: u32,
    ) {
        let _ = self.tx.send(ThumbRequest {
            target,
            generation,
            source: source.to_path_buf(),
            width: width.max(1),
            height: height.max(1),
        });
    }
}

/// Returns a cache path for the given cover and size, generating it when
/// needed. `None` means the caller should fall back to the original file.
fn ensure_thumbnail(
    cache_dir: &Path,
    source: &Path,
    width: u32,
    height: u32,
) -> (Option<PathBuf>, Option<u32>) {
    let Ok(meta) = fs::metadata(source) else {
        return (None, None);
    };
    let source_len = meta.len();
    let source_mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    // The path hash is stable (it groups all variants of one cover), the
    // variant changes when the file is replaced so stale thumbs can be pruned.
    let path_hash = fnv1a_hex(&source.display().to_string());
    let variant = format!("{source_mtime}-{source_len}");
    let prefix = format!("{path_hash}-{variant}");
    let dir = cache_dir;
    let find_cached = |extension: &str| -> Option<PathBuf> {
        let path = dir.join(format!("{prefix}-{width}x{height}.{extension}"));
        (fs::metadata(&path).is_ok_and(|meta| meta.len() > 0)).then_some(path)
    };
    for extension in ["jpg", "png"] {
        if let Some(path) = find_cached(extension) {
            let color = accent_from_file(&path);
            return (Some(path), color);
        }
    }

    let Ok(image) = image::ImageReader::open(source)
        .and_then(|reader| reader.with_guessed_format())
        .and_then(|reader| reader.decode().ok().ok_or(std::io::Error::other("decode")))
    else {
        return (None, None);
    };
    let color = accent_from_image(&image);
    // Never enlarge: small covers keep their own resolution.
    if image.width() <= width && image.height() <= height {
        return (Some(source.to_path_buf()), color);
    }
    // Preserve the aspect ratio and let GtkPicture crop with ContentFit::Cover.
    let ratio = (width as f64 / image.width() as f64).min(height as f64 / image.height() as f64);
    let target_width = (image.width() as f64 * ratio).round().max(1.0) as u32;
    let target_height = (image.height() as f64 * ratio).round().max(1.0) as u32;
    let thumbnail = image.resize(
        target_width,
        target_height,
        image::imageops::FilterType::Triangle,
    );
    let (extension, format) = if thumbnail.color().has_alpha() {
        ("png", ImageFormat::Png)
    } else {
        ("jpg", ImageFormat::Jpeg)
    };
    let mut bytes = Cursor::new(Vec::new());
    let encoded = if format == ImageFormat::Jpeg {
        JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY).encode_image(&thumbnail)
    } else {
        thumbnail.write_to(&mut bytes, ImageFormat::Png)
    };
    if encoded.is_err() {
        return (None, None);
    }
    if fs::create_dir_all(dir).is_err() {
        return (None, None);
    }
    let path = dir.join(format!("{prefix}-{width}x{height}.{extension}"));
    let tmp = dir.join(format!(
        ".{prefix}-{width}x{height}.{}.{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    if fs::write(&tmp, bytes.into_inner()).is_err() {
        let _ = fs::remove_file(&tmp);
        return (None, None);
    }
    if fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
        return (None, None);
    }
    remove_stale(dir, &path_hash, width, height, &path);
    (Some(path), color)
}

/// Average cover colour lifted toward white, used by the focus outline.
fn accent_from_image(image: &image::DynamicImage) -> Option<u32> {
    let small = image
        .resize_exact(24, 36, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let (width, height) = small.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let mut sums = [0u64; 3];
    for (_, _, pixel) in small.enumerate_pixels() {
        for channel in 0..3 {
            sums[channel] += pixel[channel] as u64;
        }
    }
    let count = (width * height).max(1) as u64;
    let mut rgb = [0u8; 3];
    for channel in 0..3 {
        let average = sums[channel] as f64 / count as f64;
        // Lift dark artwork so the thin outline stays readable without losing
        // the cover's hue.
        rgb[channel] = (average + (255.0 - average) * 0.42)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    Some(((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | rgb[2] as u32)
}

fn accent_from_file(path: &Path) -> Option<u32> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    accent_from_image(&image)
}

/// Drops thumbnails generated from an older version of the same cover (the
/// file name embeds the source mtime and length).
fn remove_stale(dir: &Path, path_hash: &str, width: u32, height: u32, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let stem = format!("{path_hash}-");
    let size = format!("-{width}x{height}.");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(&stem) && name.contains(&size) && entry.path() != keep {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_cover(path: &Path, width: u32, height: u32) {
        let image = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 120])
        });
        image.save(path).unwrap();
    }

    #[test]
    fn generates_and_reuses_a_scaled_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cover.png");
        write_cover(&source, 600, 900);
        let cache = dir.path().join("cache");

        let first = ensure_thumbnail(&cache, &source, 180, 270)
            .0
            .expect("thumbnail");
        assert!(first.starts_with(&cache));
        assert!(first.is_file());
        let size = image::image_dimensions(&first).unwrap();
        assert!(size.0 <= 180 && size.1 <= 270);

        let second = ensure_thumbnail(&cache, &source, 180, 270)
            .0
            .expect("cached thumbnail");
        assert_eq!(first, second);
    }

    #[test]
    fn small_covers_are_used_directly() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("small.png");
        write_cover(&source, 120, 180);
        let cache = dir.path().join("cache");
        let thumb = ensure_thumbnail(&cache, &source, 180, 270)
            .0
            .expect("thumbnail");
        assert_eq!(thumb, source);
        assert!(!cache.exists());
    }
}
