// SPDX-License-Identifier: GPL-3.0-or-later

//! winetricks integration for Windows game prefixes.
//!
//! The launcher ships winetricks itself (see `third_party/winetricks`) and runs
//! it against the selected Proton installation, so every user can install the
//! common Windows runtimes into a game's WINEPREFIX without preparing the
//! prefix by hand. The actual Microsoft redistributables are downloaded by
//! winetricks at runtime; they are never stored in this repository.

use std::collections::BTreeSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::fsutil::write_atomic;
use crate::launch;
use crate::model::{Game, LaunchMode};
use crate::paths::AppDirs;
use crate::proton;
use crate::settings::Settings;
use crate::util;

/// Verbs are installed once per prefix. This marker also records which verbs
/// succeeded, so adding a verb later only installs the new one.
const MARKER: &str = ".rogue-launcher-winetricks";
const FAILED: &str = ".rogue-launcher-winetricks-failed";
const TIMEOUT: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(250);

/// Built-in component set used when neither the game nor the global setting
/// provides a verb list.
pub const DEFAULT_VERBS: &str = "vcrun2022 d3dx9 d3dcompiler_47";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Minimal,
    Common,
    Moderate,
    Aggressive,
}

impl Preset {
    pub const ALL: [Self; 4] = [
        Self::Minimal,
        Self::Common,
        Self::Moderate,
        Self::Aggressive,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Common => "common",
            Self::Moderate => "moderate",
            Self::Aggressive => "aggressive",
        }
    }

    pub fn verbs(self) -> &'static str {
        match self {
            Self::Minimal => "vcrun2022",
            Self::Common => DEFAULT_VERBS,
            Self::Moderate => {
                "vcrun2022 vcrun2013 vcrun2010 d3dx9 d3dx10 d3dcompiler_43 d3dcompiler_47 xact xinput msxml6 openal"
            }
            Self::Aggressive => {
                // wmp10 is 32-bit only and always fails in the win64 prefixes
                // used by Proton; leaving it in aborted the batch and made the
                // preset look stuck.
                "vcrun2022 vcrun2013 vcrun2012 vcrun2010 vcrun2008 vcrun2005 d3dx9 d3dx10 d3dcompiler_43 d3dcompiler_47 xact xinput msxml3 msxml6 openal physx quartz dotnet48 xna40"
            }
        }
    }
}

/// Returns the preset whose verb list matches `text`, when there is one.
pub fn preset_for_text(text: &str) -> Option<Preset> {
    let parsed = parse_verbs(text);
    if parsed.is_empty() {
        return None;
    }
    Preset::ALL
        .into_iter()
        .find(|preset| parse_verbs(preset.verbs()) == parsed)
}

/// Resolves a per-game override, then the global setting, then the built-in
/// defaults. A non-empty per-game value replaces the global list entirely.
pub fn effective_verbs_text(game_override: Option<&str>, global: &str) -> Vec<String> {
    let game_text = game_override.map(str::trim).filter(|text| !text.is_empty());
    let global_text = global.trim();
    let text = game_text.unwrap_or(if global_text.is_empty() {
        DEFAULT_VERBS
    } else {
        global_text
    });
    parse_verbs(text)
}

pub fn effective_verbs(game: &Game, settings: &Settings) -> Vec<String> {
    effective_verbs_text(game.winetricks_verbs.as_deref(), &settings.winetricks_verbs)
}

#[derive(Debug, Default)]
pub struct WinetricksReport {
    /// At least one verb was attempted.
    pub ran: bool,
    /// Verbs that were attempted and succeeded.
    pub verbs: Vec<String>,
    /// Verbs that failed; the others were still attempted.
    pub failed: Vec<String>,
    /// Verbs already present in the prefix.
    pub skipped: usize,
    pub error: Option<String>,
}

/// Finds the bundled winetricks script. `WINETRICKS` overrides it; then the
/// system tool; then the copy shipped next to the binary or in the source
/// checkout.
pub fn find() -> Option<PathBuf> {
    if let Some(path) = env::var_os("WINETRICKS").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    if let Some(path) = util::which("winetricks") {
        return Some(path);
    }
    let mut candidates = Vec::new();
    if let Some(appdir) = env::var_os("APPDIR") {
        candidates.push(PathBuf::from(appdir).join("usr/share/rogue-launcher/winetricks"));
    }
    if let Ok(exe) = env::current_exe()
        && let Some(bin) = exe.parent()
    {
        // Installed tree: ~/.local/bin -> ~/.local/share/rogue-launcher.
        candidates.push(bin.join("../share/rogue-launcher/winetricks"));
        // Source checkout: target/release -> <repo>/third_party.
        candidates.push(bin.join("../../third_party/winetricks/winetricks"));
    }
    if let Some(data) = dirs::data_local_dir() {
        candidates.push(data.join("launcher-x/tools/winetricks"));
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| fs::canonicalize(&path).unwrap_or(path))
}

/// Splits a space separated verb list, dropping duplicates and anything that
/// is not a plausible verb name.
pub fn parse_verbs(text: &str) -> Vec<String> {
    const RESERVED: &[&str] = &["winetricks", "wine", "proton", "-q", "-f", "--force"];
    let mut verbs = Vec::new();
    for verb in text.split_whitespace() {
        if !verb
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+' | '.'))
        {
            continue;
        }
        if RESERVED.contains(&verb.to_ascii_lowercase().as_str()) {
            continue;
        }
        if !verbs.iter().any(|existing| existing == verb) {
            verbs.push(verb.to_string());
        }
    }
    verbs
}

/// Verbs that still need to be installed in the game's prefix.
pub fn pending_verbs(
    game: &Game,
    settings: &Settings,
    dirs: &AppDirs,
    verbs: &[String],
    retry_failed: bool,
) -> Vec<String> {
    let prefix = launch::prefix_for(game, settings, dirs);
    let wine_prefix = wine_prefix(&prefix);
    let installed = read_marker(&wine_prefix.join(MARKER));
    let failed = if retry_failed {
        BTreeSet::new()
    } else {
        read_marker(&wine_prefix.join(FAILED))
    };
    verbs
        .iter()
        .filter(|verb| !installed.contains(*verb) && !failed.contains(*verb))
        .cloned()
        .collect()
}

fn verbs_to_install(
    verbs: &[String],
    installed: &BTreeSet<String>,
    failed: &BTreeSet<String>,
    retry_failed: bool,
    force: bool,
) -> Vec<String> {
    verbs
        .iter()
        .filter(|verb| {
            (force || !installed.contains(*verb)) && (retry_failed || !failed.contains(*verb))
        })
        .cloned()
        .collect()
}

/// Installs the pending verbs into the game's prefix. Blocks until winetricks
/// exits or the timeout expires; call it from a worker thread.
pub fn install(
    game: &Game,
    settings: &Settings,
    dirs: &AppDirs,
    verbs: &[String],
    retry_failed: bool,
    force: bool,
) -> WinetricksReport {
    let mut report = WinetricksReport::default();
    if game.launch_mode != LaunchMode::Umu || !game.is_windows() {
        return report;
    }
    let verbs = parse_verbs(&verbs.join(" "));
    if verbs.is_empty() {
        return report;
    }
    let prefix = launch::prefix_for(game, settings, dirs);
    let wine_prefix = wine_prefix(&prefix);
    let marker = wine_prefix.join(MARKER);
    let failed_marker = wine_prefix.join(FAILED);
    let installed = read_marker(&marker);
    let mut failed_set = read_marker(&failed_marker);
    let pending = verbs_to_install(&verbs, &installed, &failed_set, retry_failed, force);
    report.skipped = verbs.len() - pending.len();
    if pending.is_empty() {
        return report;
    }

    let Some(script) = find() else {
        report.error = Some("winetricks was not found".to_string());
        return report;
    };
    if needs_cabextract(&pending) && util::which("cabextract").is_none() {
        report.error = Some(
            "cabextract is required by winetricks; install it (for example with your package manager) and try again"
                .to_string(),
        );
        return report;
    }
    if util::which("curl").is_none() && util::which("wget").is_none() {
        report.error = Some("winetricks needs curl or wget to download components".to_string());
        return report;
    }
    let installation = match proton::resolve(settings, game) {
        Ok(installation) => installation,
        Err(error) => {
            report.error = Some(format!("could not resolve Proton: {error}"));
            return report;
        }
    };
    let wine_bin = installation.path.join("files/bin");
    let wine = wine_bin.join("wine");
    if !wine.is_file() {
        report.error = Some(format!(
            "the selected Proton installation has no wine binary: {}",
            wine.display()
        ));
        return report;
    }
    if let Err(error) = fs::create_dir_all(&wine_prefix) {
        report.error = Some(format!("could not create the prefix: {error}"));
        return report;
    }
    let _ = fs::create_dir_all(dirs.logs_dir());

    let mut done = installed;
    let mut failed_verbs = Vec::new();
    install_group(
        &script,
        &pending,
        &prefix,
        &wine_prefix,
        &installation,
        dirs,
        game,
        &marker,
        &failed_marker,
        &mut done,
        &mut failed_set,
        &mut failed_verbs,
        &mut report,
    );
    if !failed_verbs.is_empty() {
        report.error = Some(format!("failed: {}", failed_verbs.join(", ")));
    }
    report.failed = failed_verbs;
    report
}

/// Installs a group in one winetricks process. A failing batch is split in
/// halves so one bad verb cannot abort the rest of the preset; a singleton
/// failure is recorded exactly like before.
#[allow(clippy::too_many_arguments)]
fn install_group(
    script: &Path,
    verbs: &[String],
    prefix: &Path,
    wine_prefix: &Path,
    installation: &proton::ProtonInstallation,
    dirs: &AppDirs,
    game: &Game,
    marker: &Path,
    failed_marker: &Path,
    done: &mut BTreeSet<String>,
    failed_set: &mut BTreeSet<String>,
    failed_verbs: &mut Vec<String>,
    report: &mut WinetricksReport,
) {
    if verbs.is_empty() {
        return;
    }
    report.ran = true;
    match run_winetricks(script, verbs, prefix, wine_prefix, installation, dirs, game) {
        Ok(()) => {
            for verb in verbs {
                done.insert(verb.clone());
                failed_set.remove(verb);
                report.verbs.push(verb.clone());
            }
            if let Err(error) = write_marker(marker, done) {
                tracing::warn!("could not write the winetricks marker: {error}");
            }
            if let Err(error) = write_marker(failed_marker, failed_set) {
                tracing::warn!("could not write the winetricks failure marker: {error}");
            }
        }
        Err(error) if verbs.len() > 1 => {
            tracing::warn!(
                "winetricks batch for {} failed: {error}; isolating the failing verb",
                game.name
            );
            let mid = verbs.len() / 2;
            install_group(
                script,
                &verbs[..mid],
                prefix,
                wine_prefix,
                installation,
                dirs,
                game,
                marker,
                failed_marker,
                done,
                failed_set,
                failed_verbs,
                report,
            );
            install_group(
                script,
                &verbs[mid..],
                prefix,
                wine_prefix,
                installation,
                dirs,
                game,
                marker,
                failed_marker,
                done,
                failed_set,
                failed_verbs,
                report,
            );
        }
        Err(error) => {
            let verb = &verbs[0];
            tracing::warn!("winetricks {verb} for {}: {error}", game.name);
            failed_set.insert(verb.clone());
            if let Err(error) = write_marker(failed_marker, failed_set) {
                tracing::warn!("could not write the winetricks failure marker: {error}");
            }
            failed_verbs.push(verb.clone());
        }
    }
}

fn run_winetricks(
    script: &Path,
    verbs: &[String],
    prefix: &Path,
    wine_prefix: &Path,
    installation: &proton::ProtonInstallation,
    dirs: &AppDirs,
    game: &Game,
) -> Result<(), String> {
    let wine_bin = installation.path.join("files/bin");
    let wine = wine_bin.join("wine");
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dirs.logs_dir().join("winetricks.log"))
        .map_err(|error| format!("could not open logs/winetricks.log: {error}"))?;
    writeln!(
        log,
        "\n== winetricks {} for {} in {}",
        verbs.join(" "),
        game.name,
        wine_prefix.display()
    )
    .map_err(|error| format!("could not write logs/winetricks.log: {error}"))?;
    let log_err = log
        .try_clone()
        .map_err(|error| format!("could not open logs/winetricks.log: {error}"))?;

    let mut command = Command::new(script);
    command.arg("-q");
    for verb in verbs {
        command.arg(verb);
    }
    command
        .env("WINEPREFIX", wine_prefix)
        .env("WINE", &wine)
        .env("WINESERVER", wine_bin.join("wineserver"))
        .env("WINELOADER", &wine)
        .env("WINEDEBUG", "-all")
        .env("STEAM_COMPAT_DATA_PATH", prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));

    if let Some(home) = dirs::home_dir() {
        command.env(
            "STEAM_COMPAT_CLIENT_INSTALL_PATH",
            home.join(".steam/steam"),
        );
    }
    if let Some(path) = winetricks_path(&wine_bin) {
        command.env("PATH", path);
    }
    if let Some(dll_path) = wine_dll_path(&installation.path) {
        command.env("WINEDLLPATH", dll_path);
    }
    if let Some(library_path) = wine_library_path(&installation.path) {
        command.env("LD_LIBRARY_PATH", library_path);
    }
    command.process_group(0);

    let mut child = command
        .spawn()
        .map_err(|error| format!("could not start winetricks: {error}"))?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < TIMEOUT => std::thread::sleep(POLL),
            Ok(None) => {
                terminate(&mut child);
                break None;
            }
            Err(error) => {
                terminate(&mut child);
                return Err(format!("could not wait for winetricks: {error}"));
            }
        }
    };

    match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => Err(format!("exit status {}", status.code().unwrap_or(-1))),
        None => Err(format!(
            "timed out after {} minutes",
            TIMEOUT.as_secs() / 60
        )),
    }
}

fn wine_prefix(root: &Path) -> PathBuf {
    let pfx = root.join("pfx");
    if pfx.is_dir() {
        return pfx;
    }
    if root.join("system.reg").is_file() || root.join("drive_c").is_dir() {
        return root.to_path_buf();
    }
    // umu and Proton compat data store the real Wine prefix in `pfx`; create it
    // there so the game and winetricks share the same prefix.
    pfx
}

fn needs_cabextract(verbs: &[String]) -> bool {
    verbs.iter().any(|verb| {
        let verb = verb.to_ascii_lowercase();
        verb.starts_with("vcrun")
            || verb.starts_with("d3dx")
            || verb.starts_with("d3dcompiler")
            || verb.starts_with("dotnet")
            || verb.starts_with("msxml")
            || verb.starts_with("wmp")
            || matches!(verb.as_str(), "xact" | "xinput" | "physx" | "quartz")
    })
}

fn winetricks_path(wine_bin: &Path) -> Option<std::ffi::OsString> {
    let existing = env::var_os("PATH").unwrap_or_default();
    let mut paths: Vec<PathBuf> = env::split_paths(&existing).collect();
    paths.insert(0, wine_bin.to_path_buf());
    env::join_paths(paths).ok()
}

fn wine_dll_path(proton: &Path) -> Option<std::ffi::OsString> {
    let root = proton.join("files/lib/wine");
    let mut paths = Vec::new();
    for arch in ["x86_64-unix", "i386-unix", "x86_64-windows", "i386-windows"] {
        let path = root.join(arch);
        if path.is_dir() {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return None;
    }
    env::join_paths(paths).ok()
}

fn wine_library_path(proton: &Path) -> Option<std::ffi::OsString> {
    let existing = env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
    let mut paths: Vec<PathBuf> = env::split_paths(&existing).collect();
    for dir in ["files/lib64", "files/lib"] {
        let path = proton.join(dir);
        if path.is_dir() {
            paths.insert(0, path);
        }
    }
    env::join_paths(paths).ok()
}

fn terminate(child: &mut std::process::Child) {
    let pid = child.id() as i32;
    unsafe {
        libc::kill(-pid, libc::SIGTERM);
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(POLL);
    }
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let _ = child.wait();
}

fn read_marker(path: &Path) -> BTreeSet<String> {
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn write_marker(path: &Path, verbs: &BTreeSet<String>) -> std::io::Result<()> {
    let mut text = String::new();
    for verb in verbs {
        text.push_str(verb);
        text.push('\n');
    }
    write_atomic(path, text.as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verb_list_is_cleaned_and_deduplicated() {
        assert_eq!(
            parse_verbs("winetricks -q vcrun2022  d3dx9\tvcrun2022 bad;verb dotnet48"),
            vec![
                "vcrun2022".to_string(),
                "d3dx9".to_string(),
                "dotnet48".to_string()
            ]
        );
    }

    #[test]
    fn marker_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MARKER);
        let mut verbs = BTreeSet::new();
        verbs.insert("vcrun2022".to_string());
        verbs.insert("d3dx9".to_string());
        write_marker(&path, &verbs).unwrap();
        assert_eq!(read_marker(&path), verbs);
    }

    #[test]
    fn cabextract_is_required_for_common_verbs() {
        assert!(needs_cabextract(&["vcrun2022".to_string()]));
        assert!(needs_cabextract(&["d3dx9".to_string()]));
        assert!(!needs_cabextract(&["corefonts".to_string()]));
    }

    #[test]
    fn manual_install_can_reinstall_an_installed_verb() {
        let verbs = vec!["vcrun2022".to_string()];
        let installed = BTreeSet::from(["vcrun2022".to_string()]);
        let failed = BTreeSet::new();
        assert!(verbs_to_install(&verbs, &installed, &failed, true, false).is_empty());
        assert_eq!(
            verbs_to_install(&verbs, &installed, &failed, true, true),
            verbs
        );
    }

    #[test]
    fn effective_verbs_follow_game_then_global_then_defaults() {
        assert_eq!(
            effective_verbs_text(Some("dotnet48"), "vcrun2022"),
            vec!["dotnet48".to_string()]
        );
        assert_eq!(
            effective_verbs_text(None, "vcrun2010"),
            vec!["vcrun2010".to_string()]
        );
        assert_eq!(effective_verbs_text(None, ""), parse_verbs(DEFAULT_VERBS));
        assert_eq!(
            effective_verbs_text(Some("  "), "vcrun2010"),
            vec!["vcrun2010".to_string()]
        );
    }

    #[test]
    fn presets_are_recognized_by_their_verb_list() {
        assert_eq!(
            preset_for_text(Preset::Common.verbs()),
            Some(Preset::Common)
        );
        assert_eq!(
            preset_for_text(Preset::Aggressive.verbs()),
            Some(Preset::Aggressive)
        );
        assert_eq!(preset_for_text("dotnet48"), None);
    }

    #[test]
    fn failed_verbs_are_skipped_automatically_but_retried_manually() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = AppDirs::from_root(&dir.path().join("data"));
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(prefix.join("pfx")).unwrap();
        let mut game = Game::new(
            "local:test",
            "Test",
            crate::model::Source::Local,
            LaunchMode::Umu,
        );
        game.prefix = Some(prefix.clone());
        let verbs = vec![
            "vcrun2022".to_string(),
            "dotnet40".to_string(),
            "d3dx9".to_string(),
        ];
        let mut installed = BTreeSet::new();
        installed.insert("vcrun2022".to_string());
        write_marker(&prefix.join("pfx").join(MARKER), &installed).unwrap();
        let mut failed = BTreeSet::new();
        failed.insert("dotnet40".to_string());
        write_marker(&prefix.join("pfx").join(FAILED), &failed).unwrap();
        let settings = Settings::default();
        assert_eq!(
            pending_verbs(&game, &settings, &dirs, &verbs, false),
            vec!["d3dx9".to_string()]
        );
        assert_eq!(
            pending_verbs(&game, &settings, &dirs, &verbs, true),
            vec!["dotnet40".to_string(), "d3dx9".to_string()]
        );
    }

    #[test]
    fn compat_data_uses_the_pfx_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("compat");
        fs::create_dir_all(root.join("pfx")).unwrap();
        fs::create_dir_all(root.join("drive_c")).unwrap();
        assert_eq!(wine_prefix(&root), root.join("pfx"));

        let plain = dir.path().join("plain");
        fs::create_dir_all(plain.join("drive_c")).unwrap();
        assert_eq!(wine_prefix(&plain), plain);

        let fresh = dir.path().join("fresh");
        assert_eq!(wine_prefix(&fresh), fresh.join("pfx"));
    }
}
