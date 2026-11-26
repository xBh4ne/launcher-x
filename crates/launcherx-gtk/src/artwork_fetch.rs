// SPDX-License-Identifier: GPL-3.0-or-later

//! Background worker that resolves SteamGridDB heroes, logos and icons.
//!
//! Navigation can move faster than the network. The worker keeps only the
//! latest pending request, so scrolling through the home strip never builds a
//! queue of stale downloads. Completed assets are cached in core and delivered
//! to the main loop as a `Job::Artwork`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use launcherx_core::artwork::{ArtworkCache, fetch_artwork};
use launcherx_core::model::Game;

use crate::jobs::Job;

struct Request {
    game: Game,
    api_key: String,
}

pub struct ArtworkFetcher {
    tx: Sender<Request>,
}

impl ArtworkFetcher {
    pub fn start(index: PathBuf, artwork_root: PathBuf, jobs: Sender<Job>) -> Self {
        let (tx, rx) = channel::<Request>();
        std::thread::Builder::new()
            .name("launcherx-artwork".into())
            .spawn(move || {
                let mut cache = ArtworkCache::open(&index);
                loop {
                    let Ok(mut request) = rx.recv() else {
                        return;
                    };
                    while let Ok(newer) = rx.try_recv() {
                        request = newer;
                    }
                    let paths = fetch_artwork(
                        &request.game,
                        &request.api_key,
                        &artwork_root,
                        &mut cache,
                        false,
                    );
                    if let Some(logo) = paths.logo.as_deref() {
                        trim_logo(logo);
                    }
                    let error = paths.is_empty().then(|| "no artwork found".to_string());
                    if jobs
                        .send(Job::Artwork {
                            game_id: request.game.id,
                            paths,
                            error,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            })
            .ok();
        Self { tx }
    }

    pub fn request(&self, game: &Game, api_key: &str) {
        let _ = self.tx.send(Request {
            game: game.clone(),
            api_key: api_key.to_string(),
        });
    }
}

/// Transparent PNG logos often carry a large empty border, which made the
/// logo look offset from the left edge. Trim the alpha bounds once after a
/// download; the core cache continues to point at the same file.
fn trim_logo(path: &Path) {
    if path.extension().and_then(|ext| ext.to_str()) != Some("png") {
        return;
    }
    let Ok(image) = image::open(path) else {
        return;
    };
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0;
    let mut max_y = 0;
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel[3] <= 8 {
            continue;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if max_x < min_x || max_y < min_y {
        return;
    }
    if min_x == 0 && min_y == 0 && max_x + 1 == width && max_y + 1 == height {
        return;
    }
    let cropped =
        image::imageops::crop_imm(&image, min_x, min_y, max_x - min_x + 1, max_y - min_y + 1)
            .to_image();
    let tmp = path.with_extension("trim.png");
    if cropped.save(&tmp).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    } else {
        tracing::debug!("trimmed logo {}", path.display());
    }
}
