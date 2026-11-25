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
    /// Print the resolved launch command for a game id and exit.
    #[arg(long, value_name = "GAME_ID")]
    check: Option<String>,
    /// Launch a game directly and print the result (for debugging).
    #[arg(long, value_name = "GAME_ID")]
    launch: Option<String>,
}

fn main() {
    let args = Args::parse();
    filter_glib_logs();
    init_logging();

    if let Some(id) = &args.check {
        check_launch(id);
        return;
    }
    if let Some(id) = &args.launch {
        launch_now(id);
        return;
    }

    let application = adw::Application::new(Some(APP_ID), gio::ApplicationFlags::NON_UNIQUE);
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

fn check_launch(id: &str) {
    use launcherx_core::launch::LaunchPlan;
    use launcherx_core::library::Library;
    use launcherx_core::paths::AppDirs;
    use launcherx_core::settings;

    let dirs = AppDirs::system();
    let settings = settings::load_settings(&dirs.settings_file()).settings;
    let library = Library::open(dirs.library_file()).library;
    let Some(game) = library.game(id) else {
        println!("Game \"{id}\" is not in the library");
        return;
    };
    println!("Game: {} ({})", game.name, game.id);
    println!(
        "Source: {}, launch mode: {}",
        game.source.label(),
        game.launch_mode.label()
    );
    println!("Executable: {:?}", game.executable);
    println!("Online-fix: {}, app id: {:?}", game.online_fix, game.app_id);
    for install in launcherx_core::proton::discover() {
        println!(
            "Proton found: {} -> {}",
            install.label(),
            install.path.display()
        );
    }
    match LaunchPlan::build(game, &settings, &dirs) {
        Ok(plan) => {
            println!("Command: {}", plan.command_line());
            println!("Working dir: {:?}", plan.working_dir);
            for (key, value) in &plan.env {
                println!("  {key}={value}");
            }
        }
        Err(error) => println!("Launch error: {error}"),
    }
}

fn launch_now(id: &str) {
    use launcherx_core::launch::{self, LaunchPlan};
    use launcherx_core::library::Library;
    use launcherx_core::paths::AppDirs;
    use launcherx_core::settings;

    let dirs = AppDirs::system();
    let settings = settings::load_settings(&dirs.settings_file()).settings;
    let library = Library::open(dirs.library_file()).library;
    let Some(game) = library.game(id) else {
        println!("Game \"{id}\" is not in the library");
        return;
    };
    if game.online_fix {
        println!("ensure Steam: {:?}", launch::ensure_steam(&settings));
    }
    match LaunchPlan::build(game, &settings, &dirs).and_then(|plan| {
        println!("command: {}", plan.command_line());
        plan.spawn(&dirs)
    }) {
        Ok(pid) => println!("started pid {pid}"),
        Err(error) => println!("launch error: {error}"),
    }
}

/// Some desktops ship an xdg-desktop-portal without the Inhibit interface.
/// GDK warns about it on every startup even though nothing in the app needs
/// session inhibition, so drop only that specific message.
fn filter_glib_logs() {
    glib::log_set_writer_func(|level, fields| {
        let domain = fields
            .iter()
            .find(|field| field.key() == "GLIB_DOMAIN")
            .and_then(glib::LogField::value_str)
            .unwrap_or_default();
        let message = fields
            .iter()
            .find(|field| field.key() == "MESSAGE")
            .and_then(glib::LogField::value_str)
            .unwrap_or_default();
        if domain == "Gdk" && message.contains("org.freedesktop.portal.Inhibit") {
            return glib::LogWriterOutput::Handled;
        }
        glib::log_writer_default(level, fields)
    });
}
