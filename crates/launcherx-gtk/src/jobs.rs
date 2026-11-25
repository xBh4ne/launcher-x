// SPDX-License-Identifier: GPL-3.0-or-later

//! Messages sent from background threads to the GTK main loop.

use std::path::PathBuf;

use launcherx_core::import::ImportReport;

/// One decoded animation frame, ready to become a `GdkMemoryTexture`.
#[derive(Debug)]
pub struct CoverFrame {
    pub game_id: String,
    /// Tile generation that produced the frame; stale frames are ignored.
    pub generation: u64,
    pub width: i32,
    pub height: i32,
    pub stride: usize,
    pub has_alpha: bool,
    pub pixels: Vec<u8>,
}

#[derive(Debug)]
pub enum Job {
    /// Library scan finished.
    Scanned(ImportReport),
    /// An animated cover frame was decoded in a worker thread.
    CoverFrame(CoverFrame),
    /// A cover was downloaded; `None` means the download failed.
    Cover {
        game_id: String,
        path: Option<PathBuf>,
        error: Option<String>,
    },
    /// A game process was started (or failed to start).
    Launched {
        game_id: String,
        error: Option<String>,
        pid: Option<u32>,
    },
    /// A generic message to show as a toast (from background workers).
    Message(String),
}

pub type Sender = std::sync::mpsc::Sender<Job>;
pub type Receiver = std::sync::mpsc::Receiver<Job>;

pub fn channel() -> (Sender, Receiver) {
    std::sync::mpsc::channel()
}
