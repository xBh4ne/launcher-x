// SPDX-License-Identifier: GPL-3.0-or-later

//! Messages sent from background threads to the GTK main loop.

use std::path::PathBuf;

use launcherx_core::import::ImportReport;

#[derive(Debug)]
pub enum Job {
    /// Library scan finished.
    Scanned(ImportReport),
    /// A cover was decoded in a worker thread, ready to paint on the main thread.
    CoverFrame {
        game_id: String,
        path: PathBuf,
        png: Vec<u8>,
        animated: bool,
    },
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
    },
}

pub type Sender = std::sync::mpsc::Sender<Job>;
pub type Receiver = std::sync::mpsc::Receiver<Job>;

pub fn channel() -> (Sender, Receiver) {
    std::sync::mpsc::channel()
}
