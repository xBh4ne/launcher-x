// SPDX-License-Identifier: GPL-3.0-or-later

//! Folder based import for games that do not use a store launcher.
//!
//! The user picks one or more library folders. Every direct child folder is
//! treated as a game; the root itself is also considered when it contains an
//! executable. Rescanning keeps ids stable, so user edits survive.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::ImportReport;
use crate::executables::{self, ExecutableCandidate};
use crate::fixes;
use crate::model::{Game, LaunchMode, Source, meta};
use crate::util::{fnv1a_hex, prettify_name};

/// Builds an ID that is stable for a given game folder.
pub fn game_id(root: &Path) -> String {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    format!("local:{}", fnv1a_hex(&canonical.display().to_string()))
}

pub fn import(roots: &[PathBuf]) -> ImportReport {
    let mut report = ImportReport::default();
    for root in roots {
        if !root.is_dir() {
            report.warnings.push(format!(
                "local library folder does not exist: {}",
                root.display()
            ));
            continue;
        }
        let mut folders = Vec::new();
        match fs::read_dir(root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                        folders.push(entry.path());
                    }
                }
            }
            Err(error) => {
                report
                    .warnings
                    .push(format!("cannot read {}: {error}", root.display()));
                continue;
            }
        }

        // The library root itself may be the game folder.
        if let Some(exe) = executables::best_executable(root)
            && exe.path.parent() == Some(root)
            && let Some(game) = game_from_folder(root, exe)
        {
            report.games.push(game);
            continue;
        }

        folders.sort();
        for folder in folders {
            let Some(exe) = executables::best_executable(&folder) else {
                report
                    .warnings
                    .push(format!("no executable found in {}", folder.display()));
                continue;
            };
            if let Some(game) = game_from_folder(&folder, exe) {
                report.games.push(game);
            }
        }
    }
    report.games = super::dedupe(report.games);
    report
}

fn game_from_folder(root: &Path, exe: ExecutableCandidate) -> Option<Game> {
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .map(prettify_name)
        .filter(|name| !name.is_empty())?;
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let launch_mode = match exe.kind {
        executables::ExecutableKind::Windows => LaunchMode::Umu,
        executables::ExecutableKind::Linux => LaunchMode::Native,
    };
    let mut game = Game::new(game_id(&root), name, Source::Local, launch_mode);
    game.executable = Some(exe.path.clone());
    game.working_dir = Some(exe.path.parent().unwrap_or(&root).to_path_buf());
    game.meta
        .insert(meta::ROOT.into(), Value::String(root.display().to_string()));
    game.meta.insert(
        meta::PLATFORM.into(),
        Value::String(exe.kind.platform().to_string()),
    );

    let fix = fixes::detect(exe.path.parent().unwrap_or(&root), Some(&root));
    if fix.detected {
        game.online_fix = true;
        if let Some(appid) = fix.app_id {
            game.app_id = Some(appid.clone());
            game.meta
                .insert("onlinefix_app_id".into(), Value::String(appid));
        }
        game.meta.insert(
            meta::FIX_DLLS.into(),
            serde_json::to_value(&fix.dlls).unwrap_or_default(),
        );
        game.meta.insert(
            meta::FIX_MARKERS.into(),
            serde_json::to_value(&fix.markers).unwrap_or_default(),
        );
        if let Some(dir) = fix.fix_dir {
            game.meta.insert(
                meta::FIX_DIR.into(),
                Value::String(dir.display().to_string()),
            );
        }
    } else {
        let overrides = fixes::overrides_for(exe.path.parent().unwrap_or(&root), Some(&root));
        if !overrides.is_empty() {
            game.overrides = overrides;
        }
    }
    Some(game)
}

/// Re-scans a single root and returns only games that were not already known.
pub fn import_new(
    roots: &[PathBuf],
    known_ids: &std::collections::HashSet<String>,
) -> ImportReport {
    let mut report = import(roots);
    report.games.retain(|game| !known_ids.contains(&game.id));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_game(dir: &Path, name: &str) {
        let root = dir.join(name);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/game.exe"), vec![0u8; 100_000]).unwrap();
        fs::write(root.join("uninstall.exe"), vec![0u8; 100]).unwrap();
    }

    #[test]
    fn scans_child_folders_and_picks_main_exe() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("games");
        make_game(&root, "My_Game");
        let report = import(std::slice::from_ref(&root));
        assert_eq!(report.games.len(), 1);
        let game = &report.games[0];
        assert_eq!(game.name, "My Game");
        assert!(
            game.executable
                .as_ref()
                .unwrap()
                .ends_with("My_Game/bin/game.exe")
        );
        assert_eq!(game.launch_mode, LaunchMode::Umu);
    }

    #[test]
    fn ids_are_stable_and_unique_per_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("games");
        make_game(&root, "One");
        make_game(&root, "Two");
        let first = import(std::slice::from_ref(&root));
        let second = import(std::slice::from_ref(&root));
        assert_eq!(first.games.len(), 2);
        assert_eq!(
            first.games[0].id,
            second
                .games
                .iter()
                .find(|g| g.name == first.games[0].name)
                .unwrap()
                .id
        );
        assert_ne!(first.games[0].id, first.games[1].id);
    }

    #[test]
    fn detects_online_fix_in_local_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("games/Fixed Game");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Fixed Game.exe"), b"x").unwrap();
        fs::write(root.join("OnlineFix64.dll"), b"x").unwrap();
        let report = import(&[dir.path().join("games")]);
        assert_eq!(report.games.len(), 1);
        assert!(report.games[0].online_fix);
        assert!(report.games[0].meta.contains_key(meta::FIX_DLLS));
    }
}
