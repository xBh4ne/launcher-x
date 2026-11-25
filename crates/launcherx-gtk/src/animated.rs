// SPDX-License-Identifier: GPL-3.0-or-later

//! Animated cover decoding off the main thread.
//!
//! GTK 4 cannot display `PixbufAnimation` directly, and some distros decode
//! animated WebP frames through Glycin, which can block for hundreds of
//! milliseconds per frame. Decoding on the GTK main thread made the window
//! take many seconds to appear and made animations stutter.
//!
//! A worker thread now walks the animation, scales every frame to the tile
//! size and sends raw RGBA pixels to the main loop. The main loop only wraps
//! the bytes in a `GdkMemoryTexture`, which is cheap.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gtk::gdk::{MemoryFormat, MemoryTexture};
use gtk::gdk_pixbuf::prelude::*;
use gtk::gdk_pixbuf::{InterpType, Pixbuf, PixbufAnimation, PixbufAnimationIter};

use crate::jobs::{CoverFrame, Job, Sender};

const MIN_DELAY: Duration = Duration::from_millis(20);

/// True for formats that may contain more than one frame.
pub fn is_animated_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("webp")
                || ext.eq_ignore_ascii_case("gif")
                || ext.eq_ignore_ascii_case("apng")
        })
}

/// Invalidates any worker currently streaming this tile and returns the new
/// generation that the next worker must use.
pub fn invalidate(generation: &Arc<AtomicU64>) -> u64 {
    generation.fetch_add(1, Ordering::SeqCst) + 1
}

/// Starts streaming frames for one tile. The worker stops as soon as the
/// tile generation changes or the main loop drops the receiver.
pub fn spawn(
    game_id: String,
    path: PathBuf,
    generation: Arc<AtomicU64>,
    my_generation: u64,
    tx: Sender,
    width: i32,
    height: i32,
) {
    std::thread::spawn(move || {
        let Ok(animation) = PixbufAnimation::from_file(&path) else {
            return;
        };
        if animation.is_static_image() {
            let iter = animation.iter(Some(SystemTime::now()));
            let _ = send_frame(&game_id, my_generation, &iter.pixbuf(), &tx, width, height);
            return;
        }

        let iter = animation.iter(Some(SystemTime::now()));
        loop {
            if generation.load(Ordering::SeqCst) != my_generation {
                break;
            }
            if !send_frame(&game_id, my_generation, &iter.pixbuf(), &tx, width, height) {
                break;
            }
            let delay = frame_delay(&iter);
            if !sleep_until_stopped(delay, &generation, my_generation) {
                break;
            }
            if generation.load(Ordering::SeqCst) != my_generation {
                break;
            }
            iter.advance(SystemTime::now());
        }
    });
}

/// Creates the texture on the GTK main thread from a worker-decoded frame.
pub fn texture_for(frame: CoverFrame) -> Option<MemoryTexture> {
    let expected = frame.stride.saturating_mul(frame.height.max(0) as usize);
    if frame.width <= 0 || frame.height <= 0 || frame.pixels.len() < expected {
        return None;
    }
    let format = if frame.has_alpha {
        MemoryFormat::R8g8b8a8
    } else {
        MemoryFormat::R8g8b8
    };
    let bytes = glib::Bytes::from_owned(frame.pixels);
    Some(MemoryTexture::new(
        frame.width,
        frame.height,
        format,
        &bytes,
        frame.stride,
    ))
}

fn send_frame(
    game_id: &str,
    generation: u64,
    pixbuf: &Pixbuf,
    tx: &Sender,
    width: i32,
    height: i32,
) -> bool {
    let scaled = pixbuf
        .scale_simple(width, height, InterpType::Bilinear)
        .unwrap_or_else(|| pixbuf.clone());
    let pixels = scaled.read_pixel_bytes().to_vec();
    tx.send(Job::CoverFrame(CoverFrame {
        game_id: game_id.to_string(),
        generation,
        width: scaled.width(),
        height: scaled.height(),
        stride: scaled.rowstride() as usize,
        has_alpha: scaled.has_alpha(),
        pixels,
    }))
    .is_ok()
}

fn frame_delay(iter: &PixbufAnimationIter) -> Duration {
    iter.delay_time()
        .unwrap_or(Duration::from_millis(100))
        .max(MIN_DELAY)
}

fn sleep_until_stopped(delay: Duration, generation: &Arc<AtomicU64>, my_generation: u64) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if generation.load(Ordering::SeqCst) != my_generation {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}
