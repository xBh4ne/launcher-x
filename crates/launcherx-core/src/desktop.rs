// SPDX-License-Identifier: GPL-3.0-or-later

//! One-way `.desktop` entry sync for local games.
//!
//! Every local game gets an entry in the system applications menu that launches
//! it through Rogue Launcher. Entries are (re)created when missing or stale and
//! deleted when the game is no longer in the library. The sync is one-way: the
//! launcher never reads back manual edits from the applications folder.
//!
//! The entry icon is the game's own executable icon when it can be extracted
//! (via `icoextract`/`ffmpeg`), falling back to the SteamGridDB cover and then
//! to the Rogue Launcher icon.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fsutil::write_atomic;
use crate::model::{Game, Source};
use crate::util::slugify;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DesktopSync {
    pub created: usize,
    pub updated: usize,
    pub removed: usize,
}

/// `~/.local/share/applications` on Linux.
pub fn applications_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join("applications"))
}

/// `~/.local/share/launcher-x/icons` — extracted game icons.
pub fn icons_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join(crate::APP_SLUG).join("icons"))
}

fn entry_filename(game_id: &str) -> String {
    format!("launcher-x-{}.desktop", slugify(game_id))
}

/// Resolves the icon to use for a game's desktop entry, extracting the
/// executable icon on demand.
fn resolve_icon(game: &Game, icons_dir: &Path) -> String {
    if game.is_windows()
        && let Some(exe) = game.executable.as_ref().filter(|path| path.is_file())
    {
        let out = icons_dir.join(format!("{}.png", slugify(&game.id)));
        if out.is_file() {
            return out.display().to_string();
        }
        if let Some(png) = extract_exe_icon(exe, &out) {
            return png.display().to_string();
        }
    }
    if let Some(cover) = game.cover.as_ref().filter(|path| path.is_file())
        && let Some(ext) = cover.extension().and_then(|ext| ext.to_str())
        && matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
    {
        return cover.display().to_string();
    }
    crate::APP_ID.to_string()
}

/// Extracts the largest icon from a Windows executable into `out_png`.
fn extract_exe_icon(exe: &Path, out_png: &Path) -> Option<PathBuf> {
    use std::process::Stdio;

    let dir = out_png.parent()?;
    fs::create_dir_all(dir).ok()?;
    let ico = dir.join(format!("icon-{}.ico", std::process::id()));

    let extracted = Command::new("icoextract")
        .arg(exe)
        .arg(&ico)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !extracted {
        let _ = fs::remove_file(&ico);
        return None;
    }

    let converted = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(&ico)
        .arg(out_png)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&ico);
    if converted && out_png.is_file() {
        Some(out_png.to_path_buf())
    } else {
        let _ = fs::remove_file(out_png);
        None
    }
}

/// Builds the full `.desktop` file contents for one local game.
pub fn entry_contents(game: &Game, launcher_exe: &Path, icon: &str) -> String {
    let name = sanitize(&game.name);
    let exe = launcher_exe.display().to_string();
    let id = &game.id;
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Exec={exe} --launch {id}\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories=Game;\n\
         Comment=Launched by {}\n",
        crate::APP_NAME
    )
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '\\' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect()
}

/// Reconciles `apps_dir` with the given games, creating/updating/removing the
/// `launcher-x-*.desktop` entries it owns.
pub fn sync_into(
    apps_dir: &Path,
    icons_dir: &Path,
    games: &[Game],
    launcher_exe: &Path,
) -> DesktopSync {
    let mut report = DesktopSync::default();
    if fs::create_dir_all(apps_dir).is_err() {
        return report;
    }

    let mut expected: HashSet<String> = HashSet::new();
    for game in games.iter().filter(|game| {
        game.source == Source::Local && game.executable.as_ref().is_some_and(|p| p.is_file())
    }) {
        let filename = entry_filename(&game.id);
        expected.insert(filename.clone());
        let path = apps_dir.join(&filename);
        let icon = resolve_icon(game, icons_dir);
        let contents = entry_contents(game, launcher_exe, &icon);
        match fs::read_to_string(&path) {
            Ok(existing) if existing == contents => {}
            Ok(_) => {
                report.updated += 1;
                let _ = write_atomic(&path, contents.as_bytes(), false);
            }
            Err(_) => {
                report.created += 1;
                let _ = write_atomic(&path, contents.as_bytes(), false);
            }
        }
    }

    let Ok(entries) = fs::read_dir(apps_dir) else {
        return report;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("launcher-x-")
            && name.ends_with(".desktop")
            && !expected.contains(&name)
            && fs::remove_file(entry.path()).is_ok()
        {
            report.removed += 1;
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LaunchMode;

    fn local_game(id: &str, name: &str, exe: &Path) -> Game {
        let mut game = Game::new(id, name, Source::Local, LaunchMode::Umu);
        game.executable = Some(exe.to_path_buf());
        game
    }

    #[test]
    fn sync_creates_and_removes_entries() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        let icons = dir.path().join("icons");
        let launcher = dir.path().join("launcher-x");
        let exe = dir.path().join("Game.exe");
        fs::write(&launcher, b"").unwrap();
        fs::write(&exe, b"x").unwrap();

        let game = local_game("local:abc123", "My Game", &exe);
        let report = sync_into(&apps, &icons, std::slice::from_ref(&game), &launcher);
        assert_eq!(report.created, 1);
        let file = apps.join("launcher-x-local-abc123.desktop");
        assert!(file.is_file());
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("Name=My Game"));
        assert!(text.contains("--launch local:abc123"));

        let again = sync_into(&apps, &icons, std::slice::from_ref(&game), &launcher);
        assert_eq!(again.created, 0);
        assert_eq!(again.updated, 0);

        let removed = sync_into(&apps, &icons, &[], &launcher);
        assert_eq!(removed.removed, 1);
        assert!(!file.is_file());
    }

    #[test]
    fn entry_contents_sanitizes_name() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("G.exe");
        let game = local_game("local:1", "A\\B\nC", &exe);
        let text = entry_contents(&game, Path::new("/usr/bin/launcher-x"), "icon");
        assert!(text.contains("Name=A B C"));
    }
}
