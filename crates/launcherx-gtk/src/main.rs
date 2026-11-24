// SPDX-License-Identifier: GPL-3.0-or-later

mod animated;
mod app;
mod dialogs;
mod jobs;

use clap::Parser;
use gio::prelude::*;
use launcherx_core::{APP_ID, VERSION};

#[derive(Debug, Parser)]
#[command(name = "launcher-x", about = "A minimal Linux game launcher", version)]
struct Args {
    /// Rescan all configured sources on startup.
    #[arg(long)]
    scan: bool,
    /// Open the Preferences dialog on startup (useful for debugging).
    #[arg(long)]
    preferences: bool,
}

fn main() {
    let args = Args::parse();
    init_logging();

    let application = adw::Application::new(Some(APP_ID), gio::ApplicationFlags::default());
    application.connect_activate(move |app| app::activate(app, args.scan, args.preferences));
    // clap already consumed our arguments; GTK must not parse them again.
    let no_args: [&str; 0] = [];
    std::process::exit(application.run_with_args(&no_args).get() as i32);
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    if tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init()
        .is_err()
    {
        eprintln!("Launcher X {VERSION}: logging already initialized");
    }
}
