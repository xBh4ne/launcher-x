// SPDX-License-Identifier: GPL-3.0-or-later

//! Bundled Nunito font.
//!
//! GTK has no API to register a font file, and the AppImage must not depend on
//! the system having Nunito installed. Fontconfig reads `FONTCONFIG_FILE`
//! before GTK starts, so a tiny config that includes the system one and adds
//! the bundled folder is the dependency-free way to do it.

use std::env;
use std::fs;
use std::path::PathBuf;

const FONT_FILE: &str = "Nunito-Variable.ttf";

/// Configures fontconfig so the bundled font is available. Call before GTK is
/// initialized.
pub(crate) fn configure() {
    // A user-provided config wins: never override a custom setup.
    if env::var_os("FONTCONFIG_FILE").is_some() {
        return;
    }
    let Some(dir) = font_dir() else {
        return;
    };
    let Some(cache) = dirs::cache_dir() else {
        return;
    };
    let config_dir = cache.join(launcherx_core::APP_SLUG);
    if fs::create_dir_all(&config_dir).is_err() {
        return;
    }
    let path = config_dir.join("fonts.conf");
    let dir = dir.display().to_string();
    let xml = format!(
        "<?xml version=\"1.0\"?>\n\
         <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
         <fontconfig>\n\
         \x20 <include ignore_missing=\"yes\">/etc/fonts/fonts.conf</include>\n\
         \x20 <dir>{dir}</dir>\n\
         </fontconfig>\n"
    );
    if fs::write(&path, xml).is_err() {
        return;
    }
    // Safe: called once at the start of main, before any thread exists.
    unsafe {
        env::set_var("FONTCONFIG_FILE", &path);
    }
}

fn font_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(appdir) = env::var("APPDIR") {
        candidates.push(
            PathBuf::from(appdir)
                .join("usr/share/rogue-launcher/fonts")
                .join(FONT_FILE),
        );
    }
    if let Ok(exe) = env::current_exe()
        && let Some(bin) = exe.parent()
    {
        // Source checkout (cargo run) and the installed tree.
        candidates.push(bin.join("../../assets/fonts").join(FONT_FILE));
        candidates.push(bin.join("../share/rogue-launcher/fonts").join(FONT_FILE));
    }
    candidates.push(PathBuf::from("/usr/share/rogue-launcher/fonts").join(FONT_FILE));
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .and_then(|path| path.parent().map(PathBuf::from))
}
