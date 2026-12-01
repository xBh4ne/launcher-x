// SPDX-License-Identifier: GPL-3.0-or-later

//! Index of the files in the covers directory.
//!
//! Resolving a cover used to scan the directory for every tile and every
//! batch, which made startup quadratic (thousands of `read_dir` calls with a
//! few hundred games). The directory is scanned once per rebuild instead and
//! updated when a download writes a new file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use launcherx_core::model::Game;
use launcherx_core::util;

/// Catalogue of the files in the covers directory, scanned once per rebuild
/// instead of once per tile.
#[derive(Default)]
pub(crate) struct CoverIndex {
    static_paths: HashMap<String, PathBuf>,
    animated_paths: HashMap<String, PathBuf>,
}

impl CoverIndex {
    pub(crate) fn scan(dir: &Path) -> Self {
        let mut index = Self::default();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return index;
        };
        for entry in entries.flatten() {
            index.insert(&entry.path());
        }
        index
    }

    /// Adds or replaces the entry for one cover file.
    pub(crate) fn insert(&mut self, path: &Path) {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let Some((stem, _extension)) = name.rsplit_once('.') else {
            return;
        };
        if let Some(slug) = stem.strip_suffix("-static") {
            self.static_paths
                .insert(slug.to_string(), path.to_path_buf());
        } else if let Some(slug) = stem.strip_suffix("-animated") {
            self.animated_paths
                .insert(slug.to_string(), path.to_path_buf());
        }
    }

    /// Forgets both stored covers of a game after a full refresh removed them.
    pub(crate) fn remove(&mut self, game_id: &str) {
        let slug = util::slugify(game_id);
        self.static_paths.remove(&slug);
        self.animated_paths.remove(&slug);
    }

    pub(crate) fn resolve(&self, game: &Game, animated: bool) -> Option<PathBuf> {
        let slug = util::slugify(&game.id);
        let (wanted, other) = if animated {
            (&self.animated_paths, &self.static_paths)
        } else {
            (&self.static_paths, &self.animated_paths)
        };
        wanted
            .get(&slug)
            .or_else(|| other.get(&slug))
            .filter(|path| path.is_file())
            .cloned()
    }
}

/// Finds a stored cover matching the requested display type, falling back to
/// the other type so a game always shows something.
pub(crate) fn cover_path_for(index: &CoverIndex, game: &Game, animated: bool) -> Option<PathBuf> {
    let wanted = if animated { "animated" } else { "static" };
    let has_kind = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(&format!("-{wanted}.")))
    };
    // Prefer the path stored in the library: it is the cover the user last
    // downloaded or picked. Directory order must not decide between two files.
    if let Some(path) = &game.cover
        && path.is_file()
        && has_kind(path)
    {
        return Some(path.clone());
    }
    index
        .resolve(game, animated)
        .or_else(|| game.cover.clone().filter(|path| path.is_file()))
}
