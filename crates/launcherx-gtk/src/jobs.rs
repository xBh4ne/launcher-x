// SPDX-License-Identifier: GPL-3.0-or-later

//! Messages sent from background threads to the GTK main loop.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use launcherx_core::artwork::ArtworkPaths;
use launcherx_core::import::ImportReport;

use crate::game_session::SessionEvent;

/// One decoded animation frame, ready to become a `GdkMemoryTexture`.
#[derive(Debug, Clone)]
pub struct CoverFrame {
    pub game_id: String,
    /// Tile generation that produced the frame; stale frames are ignored.
    pub generation: u64,
    pub width: i32,
    pub height: i32,
    pub stride: usize,
    pub has_alpha: bool,
    /// RGBA/RGB pixels shared with the decoded frame cache; cloning the bytes
    /// only bumps a reference count, so playback copies no pixel data.
    pub bytes: glib::Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverPhase {
    Searching,
    Downloading,
}

/// Live state of a cover update, sent after every meaningful step.
#[derive(Debug, Clone)]
pub struct CoverProgress {
    pub done: usize,
    pub total: usize,
    pub found: usize,
    pub not_found: usize,
    pub errors: usize,
    pub current_game: Option<String>,
    pub current_provider: Option<String>,
    pub phase: CoverPhase,
}

/// Final report of a cover update.
#[derive(Debug, Clone)]
pub struct CoverSummary {
    pub total: usize,
    pub processed: usize,
    pub found: usize,
    pub not_found: usize,
    pub errors: usize,
    /// Number of covers downloaded from each source, in display order.
    pub sources: BTreeMap<String, usize>,
    /// Games that ended without a cover, as `(game id, title)`.
    pub missing: Vec<(String, String)>,
    pub duration: Duration,
    pub cancelled: bool,
}

/// Which view requested a cover thumbnail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverTarget {
    /// Grid tile, identified by game id.
    Grid(String),
    /// List row, identified by game id.
    List(String),
    /// Big Picture card or detail artwork, identified by game id.
    BigPicture(String),
}

#[derive(Debug)]
pub enum Job {
    /// Library scan finished.
    Scanned(ImportReport),
    /// An animated cover frame was decoded in a worker thread.
    CoverFrame(CoverFrame),
    /// A frame worker finished preparing its frames and started playback.
    /// Used to bound how many covers are decoded at the same time while all
    /// visible ones keep playing.
    AnimationReady { token: u64 },
    /// A scaled cover thumbnail was produced (or failed) in a worker thread.
    CoverThumb {
        target: CoverTarget,
        generation: u64,
        path: Option<PathBuf>,
    },
    /// An animation worker exited and released its frame budget slot.
    AnimationEnded { token: u64 },
    /// A cover was downloaded; `None` means the download failed.
    Cover {
        game_id: String,
        path: Option<PathBuf>,
        error: Option<String>,
    },
    /// A blurred contextual backdrop was prepared (or failed).
    Backdrop {
        game_id: String,
        generation: u64,
        path: Option<PathBuf>,
    },
    /// A heavily blurred copy of the hero, used by the Home glass panel.
    HomeBlur {
        game_id: String,
        generation: u64,
        path: Option<PathBuf>,
    },
    /// Two colours sampled from a cover plus the per-game Big Picture palette.
    CoverColors {
        game_id: String,
        generation: u64,
        colors: Option<(u32, u32)>,
        palette: Option<crate::dynamic_theme::Palette>,
    },
    /// SteamGridDB hero/logo/icon assets were resolved (or failed).
    Artwork {
        game_id: String,
        paths: ArtworkPaths,
        error: Option<String>,
    },
    /// Live cover update state.
    CoverProgress(CoverProgress),
    /// Final cover update report.
    CoverSummary(CoverSummary),
    /// A game process was started (or failed to start).
    Launched {
        game_id: String,
        error: Option<String>,
        pid: Option<u32>,
    },
    /// Background game-session monitor transition.
    GameSession(SessionEvent),
    /// A generic message to show as a toast (from background workers).
    Message(String),
}

pub type Sender = std::sync::mpsc::Sender<Job>;
pub type Receiver = std::sync::mpsc::Receiver<Job>;

pub fn channel() -> (Sender, Receiver) {
    std::sync::mpsc::channel()
}
