// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Path, PathBuf};

/// Directories that never contain the game's main executable.
const JUNK_DIRS: &[&str] = &[
    "_commonredist",
    "commonredist",
    "redist",
    "redistributables",
    "installers",
    "directx",
    "directx9",
    "dxsetup",
    "dotnet",
    "support",
    "easyanticheat",
    "battleye",
    "vcredist",
    "crashhandler",
    "unitycrashhandler",
    "node_modules",
    "__pycache__",
    "steamapps",
];

/// Folder names that are part of a game layout, not games themselves.
const STRUCTURAL_DIRS: &[&str] = &[
    "bin",
    "bin32",
    "bin64",
    "binaries",
    "win32",
    "win64",
    "x86",
    "x64",
    "engine",
    "content",
    "data",
    "assets",
    "redist",
    "support",
    "easyanticheat",
    "battleye",
    "lib",
    "lib64",
    "lib32",
];

/// File names that are never the game the user wants to launch.
const JUNK_EXE_PREFIXES: &[&str] = &[
    "unins",
    "uninstall",
    "vcredist",
    "vc_redist",
    "dxsetup",
    "dxwebsetup",
    "dotnet",
    "oalinst",
    "ue4prereq",
    "ue5prereq",
    "unitycrashhandler",
    "crashreport",
    "crashpad_handler",
    "setup",
    "install",
    "7za",
    "ffmpeg",
    "python",
    "pythonw",
    "steam",
    "steamwebhelper",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableKind {
    Windows,
    Linux,
}

impl ExecutableKind {
    pub fn label(self) -> &'static str {
        match self {
            ExecutableKind::Windows => "Windows (.exe)",
            ExecutableKind::Linux => "Linux (native)",
        }
    }

    pub fn platform(self) -> &'static str {
        match self {
            ExecutableKind::Windows => "windows",
            ExecutableKind::Linux => "linux",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExecutableCandidate {
    pub path: PathBuf,
    pub size: u64,
    pub score: i64,
    pub kind: ExecutableKind,
}

impl ExecutableCandidate {
    pub fn display_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("executable")
            .to_string()
    }

    pub fn relative_to(&self, root: &Path) -> String {
        self.path
            .strip_prefix(root)
            .unwrap_or(&self.path)
            .display()
            .to_string()
    }
}

/// Finds likely game executables below `root`.
///
/// Windows `.exe` files are ranked above Linux ELF binaries. Installers,
/// crash handlers and redistributables are filtered out.
pub fn find_executables(root: &Path) -> Vec<ExecutableCandidate> {
    let mut candidates = Vec::new();
    let folder_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let mut budget = 4000usize;
    walk(root, 0, 4, &folder_name, &mut candidates, &mut budget);
    candidates.sort_by(|a, b| b.score.cmp(&a.score).then(b.size.cmp(&a.size)));
    candidates.truncate(50);
    candidates
}

pub fn best_executable(root: &Path) -> Option<ExecutableCandidate> {
    find_executables(root).into_iter().next()
}

pub fn is_structural_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    STRUCTURAL_DIRS.contains(&lower.as_str())
}

pub fn is_junk_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with('.') || JUNK_DIRS.iter().any(|junk| lower.contains(junk))
}

fn walk(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    folder_name: &str,
    out: &mut Vec<ExecutableCandidate>,
    budget: &mut usize,
) {
    if depth > max_depth || *budget == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if depth > 0 && is_junk_dir(&name) {
                continue;
            }
            walk(&path, depth + 1, max_depth, folder_name, out, budget);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Some(kind) = classify(&path) else {
            continue;
        };
        if is_junk_executable(&path) {
            continue;
        }
        let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        out.push(ExecutableCandidate {
            path: path.clone(),
            size,
            score: score(&path, size, depth, folder_name, kind),
            kind,
        });
    }
}

fn classify(path: &Path) -> Option<ExecutableKind> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".exe") {
        return Some(ExecutableKind::Windows);
    }
    if name.ends_with(".so") || name.contains(".so.") || name.ends_with(".dll") {
        return None;
    }
    if path
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "lib" | "lib64" | "lib32"
            )
        })
    {
        return None;
    }
    if !crate::util::is_executable(path) {
        return None;
    }
    let mut header = [0u8; 4];
    use std::io::Read;
    let mut file = fs::File::open(path).ok()?;
    file.read_exact(&mut header).ok()?;
    (header == *b"\x7fELF").then_some(ExecutableKind::Linux)
}

fn is_junk_executable(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    JUNK_EXE_PREFIXES
        .iter()
        .any(|prefix| stem.starts_with(prefix))
}

fn score(path: &Path, size: u64, depth: usize, folder_name: &str, kind: ExecutableKind) -> i64 {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut score = ((size as f64 + 1.0).ln() * 25.0) as i64;
    if !folder_name.is_empty() && stem == folder_name {
        score += 300;
    } else if !folder_name.is_empty() && (stem.contains(folder_name) || folder_name.contains(&stem))
    {
        score += 120;
    }
    if matches!(stem.as_str(), "game" | "client" | "launcher" | "start") {
        score += 60;
    }
    score += match kind {
        ExecutableKind::Windows => 25,
        ExecutableKind::Linux => 0,
    };
    score -= depth as i64 * 20;
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_main_exe_and_skips_redist() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Among Us");
        fs::create_dir_all(game.join("_CommonRedist/DirectX")).unwrap();
        fs::write(game.join("Among Us.exe"), vec![0u8; 2_000_000]).unwrap();
        fs::write(game.join("UnityCrashHandler64.exe"), vec![0u8; 500_000]).unwrap();
        fs::write(
            game.join("_CommonRedist/DirectX/dxsetup.exe"),
            vec![0u8; 100],
        )
        .unwrap();
        let candidates = find_executables(&game);
        assert_eq!(
            candidates[0].path.file_name().unwrap().to_str().unwrap(),
            "Among Us.exe"
        );
        assert_eq!(candidates[0].kind, ExecutableKind::Windows);
    }

    #[test]
    fn finds_native_elf() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Native Game");
        fs::create_dir_all(&game).unwrap();
        let binary = game.join("native-game");
        fs::write(&binary, b"\x7fELF\x02\x01\x01\x00").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let candidates = find_executables(&game);
        assert_eq!(candidates[0].kind, ExecutableKind::Linux);
    }
}
