// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent metadata about where each cover came from.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::write_atomic;
use crate::providers::ProviderKind;
use crate::util::now_unix;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverSource {
    pub game_id: String,
    pub provider: ProviderKind,
    pub original_url: String,
    pub local_path: PathBuf,
    pub fetched_at: i64,
    pub resource_id: String,
    /// A manually chosen cover is never replaced by automatic downloads.
    #[serde(default)]
    pub manual: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CoverSources {
    path: PathBuf,
    entries: Vec<CoverSource>,
}

impl CoverSources {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<CoverSource>>(&text).ok())
            .unwrap_or_default();
        Self { path, entries }
    }

    pub fn get(&self, game_id: &str) -> Option<&CoverSource> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.game_id == game_id)
    }

    pub fn record(&mut self, source: CoverSource) {
        self.entries.retain(|entry| entry.game_id != source.game_id);
        self.entries.push(source);
    }

    pub fn remove(&mut self, game_id: &str) {
        self.entries.retain(|entry| entry.game_id != game_id);
    }

    pub fn entries(&self) -> &[CoverSource] {
        &self.entries
    }

    pub fn save(&self) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.entries)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        write_atomic(&self.path, &bytes, false)
    }

    pub fn is_manual(&self, game_id: &str) -> bool {
        self.get(game_id).is_some_and(|entry| entry.manual)
    }
}

pub fn sources_file(dirs: &crate::paths::AppDirs) -> PathBuf {
    dirs.data_dir.join("cover_sources.json")
}

pub fn record_download(
    dirs: &crate::paths::AppDirs,
    game_id: &str,
    provider: ProviderKind,
    original_url: &str,
    local_path: &Path,
    resource_id: &str,
) {
    let mut sources = CoverSources::open(sources_file(dirs));
    if sources.is_manual(game_id) {
        return;
    }
    sources.record(CoverSource {
        game_id: game_id.to_string(),
        provider,
        original_url: original_url.to_string(),
        local_path: local_path.to_path_buf(),
        fetched_at: now_unix(),
        resource_id: resource_id.to_string(),
        manual: false,
    });
    let _ = sources.save();
}

pub fn record_manual(dirs: &crate::paths::AppDirs, game_id: &str, local_path: &Path) {
    let mut sources = CoverSources::open(sources_file(dirs));
    sources.record(CoverSource {
        game_id: game_id.to_string(),
        provider: ProviderKind::SteamGridDb,
        original_url: String::new(),
        local_path: local_path.to_path_buf(),
        fetched_at: now_unix(),
        resource_id: String::new(),
        manual: true,
    });
    let _ = sources.save();
}
