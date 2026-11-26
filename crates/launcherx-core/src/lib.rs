// SPDX-License-Identifier: GPL-3.0-or-later

//! Core library for Launcher X.
//!
//! This crate intentionally has no GUI dependency so that game discovery,
//! launch planning and online-fix handling can be tested headlessly.

pub mod artwork;
pub mod cover_search;
pub mod cover_sources;
pub mod covers;
pub mod desktop;
pub mod executables;
pub mod fixes;
pub mod fsutil;
pub mod i18n;
pub mod import;
pub mod launch;
pub mod library;
pub mod model;
pub mod net;
pub mod paths;
pub mod proton;
pub mod providers;
pub mod settings;
pub mod sgdb;
pub mod util;
pub mod vdf;

/// Application id, also used for the desktop file and the GApplication id.
pub const APP_ID: &str = "io.github.xBh4ne.LauncherX";
pub const APP_NAME: &str = "Launcher X";
pub const APP_SLUG: &str = "launcher-x";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
