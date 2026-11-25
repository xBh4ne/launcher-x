// SPDX-License-Identifier: GPL-3.0-or-later

//! Cover storage and automatic download from SteamGridDB.
//!
//! Static and animated covers are stored with different file names so the
//! user can switch the display mode without downloading them again.

use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::fsutil::write_atomic;
use crate::model::Game;
use crate::paths::AppDirs;
use crate::sgdb::{GridType, SgdbClient, SgdbError};
use crate::util::slugify;

#[derive(Debug, Error)]
pub enum CoverError {
    #[error(transparent)]
    Sgdb(#[from] SgdbError),
    #[error("no cover was found for {game}")]
    NotFound { game: String },
    #[error("cover download failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Local file name for a game's cover of the given type.
pub fn cover_file(game_id: &str, kind: GridType, extension: &str) -> PathBuf {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    let extension = if extension.is_empty() {
        "png".to_string()
    } else {
        extension
    };
    let suffix = match kind {
        GridType::Static => "static",
        GridType::Animated => "animated",
    };
    PathBuf::from(format!("{}-{}.{}", slugify(game_id), suffix, extension))
}

/// Guesses the file extension from a CDN url or MIME type.
pub fn extension_from(url: &str, mime: &str) -> String {
    let from_url = url
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("")
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    if let Some(extension) = from_url
        && ["png", "jpg", "jpeg", "webp", "gif", "avif"].contains(&extension.as_str())
    {
        return extension;
    }
    match mime.to_ascii_lowercase().as_str() {
        mime if mime.contains("jpeg") => "jpg",
        mime if mime.contains("png") => "png",
        mime if mime.contains("webp") => "webp",
        mime if mime.contains("gif") => "gif",
        _ => "png",
    }
    .to_string()
}

/// Saves downloaded bytes to `covers_dir` and returns the stored path.
pub fn save_cover(
    covers_dir: &Path,
    game_id: &str,
    kind: GridType,
    url: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<PathBuf, CoverError> {
    if bytes.is_empty() {
        return Err(CoverError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "empty cover image",
        )));
    }
    let extension = extension_from(url, mime);
    let path = covers_dir.join(cover_file(game_id, kind, &extension));
    write_atomic(&path, bytes, false)?;
    Ok(path)
}

/// Searches the game by name and downloads the first matching grid.
pub fn fetch_for_game(
    client: &SgdbClient,
    game: &Game,
    kind: GridType,
    dirs: &AppDirs,
) -> Result<PathBuf, CoverError> {
    let matches = client.search(&game.name)?;
    let best = matches
        .iter()
        .find(|candidate| crate::util::slugify(&candidate.name) == crate::util::slugify(&game.name))
        .or_else(|| matches.first())
        .ok_or_else(|| CoverError::NotFound {
            game: game.name.clone(),
        })?;
    let grids = client.grids(best.id, kind)?;
    // When animated covers are requested but the game has none, fall back to a
    // static cover so the game still gets art.
    let (grids, kind) = if grids.is_empty() && kind == GridType::Animated {
        (client.grids(best.id, GridType::Static)?, GridType::Static)
    } else {
        (grids, kind)
    };
    let grid = grids.first().ok_or_else(|| CoverError::NotFound {
        game: game.name.clone(),
    })?;
    let bytes = client.download(&grid.url)?;
    save_cover(
        &dirs.covers_dir(),
        &game.id,
        kind,
        &grid.url,
        &grid.mime,
        &bytes,
    )
}

/// Downloads a specific grid chosen in the cover picker.
pub fn download_grid(
    client: &SgdbClient,
    game: &Game,
    grid: &crate::sgdb::Grid,
    kind: GridType,
    dirs: &AppDirs,
) -> Result<PathBuf, CoverError> {
    let bytes = client.download(&grid.url)?;
    save_cover(
        &dirs.covers_dir(),
        &game.id,
        kind,
        &grid.url,
        &grid.mime,
        &bytes,
    )
}

/// Downloads an Epic catalog cover (no SteamGridDB key needed).
pub fn download_url(url: &str, game: &Game, dirs: &AppDirs) -> Result<PathBuf, CoverError> {
    let agent = ureq::Agent::config_builder()
        .user_agent(format!("LauncherX/{}", crate::VERSION))
        .timeout_per_call(Some(std::time::Duration::from_secs(20)))
        .build()
        .new_agent();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|error| SgdbError::Request(error.to_string()))?;
    let bytes = response
        .body_mut()
        .read_to_vec()
        .map_err(|error| SgdbError::Request(error.to_string()))?;
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    save_cover(
        &dirs.covers_dir(),
        &game.id,
        GridType::Static,
        url,
        &mime,
        &bytes,
    )
}

/// Removes stale covers for a game, keeping the currently selected one.
pub fn cleanup(dirs: &AppDirs, game: &Game) {
    let Ok(entries) = fs::read_dir(dirs.covers_dir()) else {
        return;
    };
    let prefix = format!("{}-", slugify(&game.id));
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && game.cover.as_ref().is_none_or(|keep| keep != &entry.path())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_covers_by_type() {
        let static_path = cover_file("steam:105600", GridType::Static, "jpg");
        let animated_path = cover_file("steam:105600", GridType::Animated, "webp");
        assert_eq!(static_path.to_str().unwrap(), "steam-105600-static.jpg");
        assert_eq!(
            animated_path.to_str().unwrap(),
            "steam-105600-animated.webp"
        );
    }

    #[test]
    fn guesses_extensions() {
        assert_eq!(extension_from("https://x/y.webp?a=1", "image/webp"), "webp");
        assert_eq!(extension_from("https://x/y", "image/jpeg"), "jpg");
        assert_eq!(extension_from("https://x/y.bin", "image/png"), "png");
    }

    #[test]
    fn saves_a_cover() {
        let dir = tempfile::tempdir().unwrap();
        let path = save_cover(
            dir.path(),
            "game:1",
            GridType::Static,
            "https://x/a.JPG",
            "image/jpeg",
            b"bytes",
        )
        .unwrap();
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            "game-1-static.jpg"
        );
        assert_eq!(fs::read(&path).unwrap(), b"bytes");
    }
}
