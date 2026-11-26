// SPDX-License-Identifier: GPL-3.0-or-later

//! Main window, game grid and background job handling.

use gio::prelude::*;
use gtk::prelude::*;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use adw::prelude::*;

use launcherx_core::covers;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::import;
use launcherx_core::launch::{self, LaunchPlan};
use launcherx_core::library::Library;
use launcherx_core::model::{Game, LaunchMode, Source, meta};
use launcherx_core::paths::AppDirs;
use launcherx_core::proton::{self, ProtonInstallation};
use launcherx_core::settings::{self, CoverType, Settings, ViewMode};
use launcherx_core::{APP_NAME, util};

use crate::animated;
use crate::dialogs;
use crate::jobs::{self, CoverPhase, CoverProgress, CoverSummary, Job};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Steam,
    Epic,
    Local,
    Fixed,
}

/// Lifecycle state of a launched game, driven by real process checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameStatus {
    Idle,
    Launching,
    Running,
    Stopping,
    Error,
}

impl Filter {
    fn title(self, lang: Lang) -> &'static str {
        match self {
            Filter::All => i18n::tr(lang, "all_games"),
            Filter::Steam => i18n::tr(lang, "steam"),
            Filter::Epic => i18n::tr(lang, "epic"),
            Filter::Local => i18n::tr(lang, "local"),
            Filter::Fixed => i18n::tr(lang, "online_fix"),
        }
    }
}

struct TrackedGame {
    status: GameStatus,
    pid: Option<u32>,
    root: Option<PathBuf>,
    launched_at: Option<std::time::Instant>,
    store_launch: bool,
}

struct TileHandle {
    child: gtk::FlowBoxChild,
    picture: gtk::Picture,
    name: gtk::Label,
    status_overlay: gtk::Overlay,
    status_label: gtk::Label,
    status_spinner: gtk::Spinner,
    status_fade: Rc<RefCell<Option<glib::SourceId>>>,
    generation: Arc<AtomicU64>,
    cover_path: RefCell<Option<PathBuf>>,
    animated: Cell<bool>,
}

/// Animated cover slot in the list view.
struct ListCoverHandle {
    picture: gtk::Picture,
    stack: gtk::Stack,
    generation: Arc<AtomicU64>,
}

/// A live animated preview inside the cover picker.
pub struct PickerPreview {
    pub picture: gtk::Picture,
    pub generation: Arc<AtomicU64>,
}

pub struct AppState {
    pub dirs: AppDirs,
    pub settings: Settings,
    pub library: Library,
    pub proton: Vec<ProtonInstallation>,
    pub filter: Filter,
    pub search: String,
    /// File monitors are kept alive here.
    pub monitors: Vec<gio::FileMonitor>,
    /// Running games, keyed by game id, with their process state.
    running: BTreeMap<String, TrackedGame>,
}

pub struct Ui {
    pub state: RefCell<AppState>,
    pub window: adw::ApplicationWindow,
    pub overlay: adw::ToastOverlay,
    pub flow: gtk::FlowBox,
    pub list: gtk::ListBox,
    pub view_stack: gtk::Stack,
    pub view_group: adw::ToggleGroup,
    pub stack: gtk::Stack,
    pub status: adw::StatusPage,
    pub search: gtk::SearchEntry,
    pub sidebar_toggle: gtk::ToggleButton,
    pub sidebar_revealer: gtk::Revealer,
    pub filter_label: gtk::Label,
    pub category_list: gtk::ListBox,
    pub add_button: gtk::Button,
    pub scan_button: gtk::Button,
    pub covers_button: gtk::Button,
    pub preferences_button: gtk::Button,
    pub about_button: gtk::Button,
    pub quit_button: gtk::Button,
    pub menu_popover: gtk::Popover,
    pub cover_progress: gtk::Revealer,
    pub cover_progress_counts: gtk::Label,
    pub cover_progress_stats: gtk::Label,
    pub cover_progress_bar: gtk::ProgressBar,
    pub cover_progress_current: gtk::Label,
    pub cover_progress_source: gtk::Label,
    pub cover_cancel_button: gtk::Button,
    cover_running: Cell<bool>,
    cover_cancel: RefCell<Arc<AtomicBool>>,
    exe_prompt_queue: RefCell<Vec<String>>,
    exe_prompt_open: Cell<bool>,
    pub editor_cover_rows:
        RefCell<std::collections::HashMap<String, glib::WeakRef<adw::ActionRow>>>,
    pub picker_previews: RefCell<std::collections::HashMap<String, PickerPreview>>,
    pub tx: jobs::Sender,
    tiles: RefCell<std::collections::HashMap<String, TileHandle>>,
    list_covers: RefCell<std::collections::HashMap<String, ListCoverHandle>>,
    rx: RefCell<Option<jobs::Receiver>>,
}

pub fn activate(
    application: &adw::Application,
    scan_on_start: bool,
    open_preferences: bool,
    open_picker: Option<String>,
) {
    let started = std::time::Instant::now();
    register_icon_paths();
    let dirs = AppDirs::system();
    let _ = std::fs::create_dir_all(&dirs.config_dir);
    let _ = std::fs::create_dir_all(&dirs.data_dir);
    let _ = std::fs::create_dir_all(dirs.covers_dir());
    let _ = std::fs::create_dir_all(dirs.prefixes_dir());
    let _ = std::fs::create_dir_all(dirs.logs_dir());

    let loaded_settings = settings::load_settings(&dirs.settings_file());
    let loaded_library = Library::open(dirs.library_file());
    let lang = i18n::resolve(loaded_settings.settings.language.as_deref());
    let mut warnings = Vec::new();
    if let Some(warning) = loaded_settings.warning {
        warnings.push(warning);
    }
    if let Some(warning) = loaded_library.warning {
        warnings.push(warning);
    }

    let state = AppState {
        dirs: dirs.clone(),
        settings: loaded_settings.settings,
        library: loaded_library.library,
        proton: proton::discover(),
        filter: Filter::All,
        search: String::new(),
        monitors: Vec::new(),
        running: BTreeMap::new(),
    };

    let (tx, rx) = jobs::channel();
    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title(APP_NAME)
        .default_width(1120)
        .default_height(780)
        .build();

    let header = adw::HeaderBar::new();
    let filter_label = gtk::Label::builder()
        .label(Filter::All.title(lang))
        .css_classes(["title"])
        .build();
    header.set_title_widget(Some(&filter_label));

    let search = gtk::SearchEntry::builder()
        .placeholder_text(i18n::tr(lang, "search_games"))
        .width_request(240)
        .build();
    let search_button = gtk::MenuButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(i18n::tr(lang, "search_games"))
        .build();
    let search_popover = gtk::Popover::new();
    let search_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(8)
        .margin_end(8)
        .build();
    search_box.append(&search);
    search_popover.set_child(Some(&search_box));
    search_button.set_popover(Some(&search_popover));
    header.pack_end(&search_button);

    let sidebar_toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text(i18n::tr(lang, "toggle_categories"))
        .active(true)
        .build();
    header.pack_start(&sidebar_toggle);

    let add_button = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(i18n::tr(lang, "add_folder"))
        .build();
    header.pack_start(&add_button);
    let scan_button = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(i18n::tr(lang, "rescan"))
        .build();
    header.pack_start(&scan_button);
    let covers_button = gtk::Button::builder()
        .icon_name("folder-pictures-symbolic")
        .tooltip_text(i18n::tr(lang, "refresh_covers"))
        .build();
    header.pack_start(&covers_button);

    let view_group = adw::ToggleGroup::builder().build();
    for (name, icon, tooltip) in [
        ("grid", "view-grid-symbolic", i18n::tr(lang, "grid_view")),
        ("list", "view-list-symbolic", i18n::tr(lang, "list_view")),
    ] {
        let toggle = adw::Toggle::builder()
            .icon_name(icon)
            .tooltip(tooltip)
            .build();
        toggle.set_name(Some(name));
        view_group.add(toggle);
    }
    view_group.set_active_name(Some(state.settings.view_mode.name()));
    header.pack_end(&view_group);

    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(i18n::tr(lang, "main_menu"))
        .build();
    header.pack_end(&menu_button);
    let popover = gtk::Popover::new();
    let menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let preferences_button = gtk::Button::builder()
        .label(i18n::tr(lang, "preferences"))
        .css_classes(["flat"])
        .build();
    let about_button = gtk::Button::builder()
        .label(i18n::tr(lang, "about"))
        .css_classes(["flat"])
        .build();
    let quit_button = gtk::Button::builder()
        .label(i18n::tr(lang, "quit"))
        .css_classes(["flat"])
        .build();
    menu_box.append(&preferences_button);
    menu_box.append(&about_button);
    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_box.append(&quit_button);
    popover.set_child(Some(&menu_box));
    menu_button.set_popover(Some(&popover));

    let category_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    let epic_icon = icon_name("EpicGamesLauncher", "applications-games-symbolic");
    let online_icon = icon_name("globe-symbolic", "web-browser-symbolic");
    // Never fall back to a gamepad: a missing Steam icon must be visible as a
    // broken icon (and logged), not silently replaced by another symbol.
    let steam_icon = icon_name("steam-symbolic", "steam-symbolic");
    for (label, icon) in [
        (
            i18n::tr(lang, "all_games"),
            "input-gaming-symbolic".to_string(),
        ),
        (i18n::tr(lang, "steam"), steam_icon),
        (i18n::tr(lang, "epic"), epic_icon),
        (i18n::tr(lang, "local"), "folder-symbolic".to_string()),
        (i18n::tr(lang, "online_fix"), online_icon),
    ] {
        let row = adw::ActionRow::builder().title(label).build();
        let image = gtk::Image::builder()
            .icon_name(&icon)
            .pixel_size(20)
            .build();
        row.add_prefix(&image);
        category_list.append(&row);
    }
    if let Some(row) = category_list.row_at_index(0) {
        category_list.select_row(Some(&row));
    }
    let sidebar_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .width_request(190)
        .vexpand(true)
        .build();
    let sidebar_title = gtk::Label::builder()
        .label(i18n::tr(lang, "categories"))
        .halign(gtk::Align::Start)
        .margin_start(12)
        .margin_top(12)
        .margin_bottom(6)
        .css_classes(["dim-label", "caption"])
        .build();
    sidebar_box.append(&sidebar_title);
    sidebar_box.append(&category_list);
    let sidebar_revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideRight)
        .transition_duration(180)
        .reveal_child(true)
        .child(&sidebar_box)
        .build();

    let flow = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .hexpand(true)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(20)
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["no-hover"])
        .column_spacing(14)
        .row_spacing(14)
        .margin_top(16)
        .margin_bottom(24)
        .margin_start(16)
        .margin_end(16)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .child(&flow)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(16)
        .margin_end(16)
        .css_classes(["game-list"])
        .build();
    let list_scrolled = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .margin_end(12)
        .margin_bottom(12)
        .child(&list)
        .build();
    let view_stack = gtk::Stack::builder().hexpand(true).build();
    view_stack.add_named(&scrolled, Some("grid"));
    view_stack.add_named(&list_scrolled, Some("list"));
    view_stack.set_visible_child_name(state.settings.view_mode.name());

    let status = adw::StatusPage::builder()
        .title(i18n::tr(lang, "no_games"))
        .description(i18n::tr(lang, "no_games_desc"))
        .icon_name("applications-games-symbolic")
        .build();
    let stack = gtk::Stack::builder().hexpand(true).build();
    stack.add_named(&view_stack, Some("games"));
    stack.add_named(&status, Some("empty"));

    let main_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Live cover update panel. It sits below the header and above the grid and
    // is hidden whenever no update is running.
    let cover_progress_counts = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    let cover_progress_stats = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let cover_progress_bar = gtk::ProgressBar::builder().show_text(false).build();
    let cover_progress_current = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption"])
        .build();
    let cover_progress_source = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    let cover_progress_title = gtk::Label::builder()
        .label(i18n::tr(lang, "updating_covers"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let cover_cancel_button = gtk::Button::builder()
        .icon_name("process-stop-symbolic")
        .tooltip_text(i18n::tr(lang, "cancel"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let cover_progress_header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    cover_progress_header.append(&cover_progress_title);
    cover_progress_header.append(&cover_cancel_button);
    let cover_progress_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(5)
        .css_classes(["cover-progress"])
        .build();
    cover_progress_box.append(&cover_progress_header);
    cover_progress_box.append(&cover_progress_counts);
    cover_progress_box.append(&cover_progress_bar);
    cover_progress_box.append(&cover_progress_stats);
    cover_progress_box.append(&cover_progress_current);
    cover_progress_box.append(&cover_progress_source);
    let cover_progress = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(160)
        .reveal_child(false)
        .child(&cover_progress_box)
        .build();
    main_box.append(&cover_progress);
    main_box.append(&stack);
    stack.set_vexpand(true);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .hexpand(true)
        .vexpand(true)
        .build();
    content.append(&sidebar_revealer);
    content.append(&main_box);

    let toolbar = adw::ToolbarView::builder().build();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));

    let overlay = adw::ToastOverlay::new();
    overlay.set_child(Some(&toolbar));
    window.set_content(Some(&overlay));

    let ui = Rc::new(Ui {
        state: RefCell::new(state),
        window,
        overlay,
        flow,
        list,
        view_stack,
        view_group,
        stack,
        status,
        search,
        sidebar_toggle,
        sidebar_revealer,
        filter_label,
        category_list,
        add_button,
        scan_button,
        covers_button,
        preferences_button,
        about_button,
        quit_button,
        menu_popover: popover,
        cover_progress,
        cover_progress_counts,
        cover_progress_stats,
        cover_progress_bar,
        cover_progress_current,
        cover_progress_source,
        cover_cancel_button,
        cover_running: Cell::new(false),
        cover_cancel: RefCell::new(Arc::new(AtomicBool::new(false))),
        exe_prompt_queue: RefCell::new(Vec::new()),
        exe_prompt_open: Cell::new(false),
        editor_cover_rows: RefCell::new(std::collections::HashMap::new()),
        picker_previews: RefCell::new(std::collections::HashMap::new()),
        tx,
        tiles: RefCell::new(std::collections::HashMap::new()),
        list_covers: RefCell::new(std::collections::HashMap::new()),
        rx: RefCell::new(Some(rx)),
    });

    install_css();
    ui.connect_signals();
    ui.setup_monitors();
    for warning in warnings {
        ui.toast(&warning);
    }
    ui.rebuild();
    ui.window.present();
    ui.sync_desktop_entries();
    let ui_pending = ui.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
        let pending: Vec<String> = ui_pending
            .state
            .borrow()
            .library
            .games()
            .iter()
            .filter(|game| launcherx_core::import::local::needs_executable_choice(game))
            .map(|game| game.id.clone())
            .collect();
        ui_pending.queue_executable_prompts(pending);
    });
    if open_preferences {
        dialogs::open_settings(ui.clone());
    }
    if let Some(game_id) = open_picker {
        let ui_picker = ui.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(180), move || {
            let kind = match ui_picker.state.borrow().settings.cover_type {
                CoverType::Static => launcherx_core::sgdb::GridType::Static,
                CoverType::Animated => launcherx_core::sgdb::GridType::Animated,
            };
            dialogs::open_cover_picker(ui_picker.clone(), &game_id, kind, &ui_picker.window, None);
        });
    }

    // Render the grid after the first frame so the window appears immediately
    // even when many covers need decoding.
    let deferred = ui.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || {
        tracing::info!("window ready in {:?}", started.elapsed());
        if scan_on_start {
            deferred.start_scan(true);
        }
    });

    let weak = Rc::downgrade(&ui);
    glib::timeout_add_local(Duration::from_millis(16), move || {
        let Some(ui) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        ui.poll_jobs();
        glib::ControlFlow::Continue
    });

    let weak = Rc::downgrade(&ui);
    glib::timeout_add_local(Duration::from_secs(1), move || {
        let Some(ui) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        ui.sweep_running();
        glib::ControlFlow::Continue
    });
}

impl Ui {
    pub fn toast(&self, message: &str) {
        self.overlay.add_toast(adw::Toast::new(message));
    }

    pub fn lang(&self) -> Lang {
        i18n::resolve(self.state.borrow().settings.language.as_deref())
    }

    fn update_cover_progress(&self, progress: &CoverProgress) {
        let lang = self.lang();
        let percent = (progress.done * 100)
            .checked_div(progress.total)
            .unwrap_or(0)
            .min(100);
        let (counts, stats, searching, source_none, downloading) = match lang {
            Lang::It => (
                format!(
                    "Copertine elaborate: {}/{}  ·  Completamento: {}%",
                    progress.done, progress.total, percent
                ),
                format!(
                    "Trovate: {}  ·  Non trovate: {}  ·  Errori: {}",
                    progress.found, progress.not_found, progress.errors
                ),
                "Ricerca in corso:",
                "—",
                "Scaricamento copertina:",
            ),
            Lang::En => (
                format!(
                    "Covers processed: {}/{}  ·  Completion: {}%",
                    progress.done, progress.total, percent
                ),
                format!(
                    "Found: {}  ·  Not found: {}  ·  Errors: {}",
                    progress.found, progress.not_found, progress.errors
                ),
                "Searching for:",
                "—",
                "Downloading cover:",
            ),
        };
        self.cover_progress_counts.set_label(&counts);
        self.cover_progress_stats.set_label(&stats);
        self.cover_progress_bar
            .set_fraction((progress.done as f64 / progress.total.max(1) as f64).min(1.0));
        let phase = match progress.phase {
            CoverPhase::Searching => searching,
            CoverPhase::Downloading => downloading,
        };
        self.cover_progress_current.set_label(&format!(
            "{phase} {}",
            progress.current_game.as_deref().unwrap_or("—")
        ));
        let source = progress.current_provider.as_deref().unwrap_or(source_none);
        let source_label = match lang {
            Lang::It => format!("Fonte attuale: {source}"),
            Lang::En => format!("Current source: {source}"),
        };
        self.cover_progress_source.set_label(&source_label);
    }

    /// Recreates every tile so size and layout changes take effect.
    pub fn rebuild_tiles(self: &Rc<Self>) {
        for (_, tile) in self.tiles.borrow_mut().drain() {
            tile.generation.fetch_add(1, Ordering::SeqCst);
            self.flow.remove(&tile.child);
        }
        self.rebuild();
    }

    /// One-way sync of `launcher-x-*.desktop` entries for local games.
    pub fn sync_desktop_entries(self: &Rc<Self>) {
        let games = self.state.borrow().library.games().to_vec();
        std::thread::spawn(move || {
            let (Some(apps), Some(icons)) = (
                launcherx_core::desktop::applications_dir(),
                launcherx_core::desktop::icons_dir(),
            ) else {
                return;
            };
            let exe =
                std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("launcher-x"));
            let report = launcherx_core::desktop::sync_into(&apps, &icons, &games, &exe);
            if report.created + report.updated + report.removed > 0 {
                tracing::info!(
                    "desktop entries: {} created, {} updated, {} removed",
                    report.created,
                    report.updated,
                    report.removed
                );
            }
        });
    }

    fn connect_signals(self: &Rc<Self>) {
        let ui = self.clone();
        self.search.connect_search_changed(move |entry| {
            ui.state.borrow_mut().search = entry.text().to_string();
            ui.rebuild();
        });

        let ui = self.clone();
        self.add_button
            .connect_clicked(move |_| ui.add_library_folder());
        let ui = self.clone();
        self.scan_button
            .connect_clicked(move |_| ui.start_scan(true));
        let ui = self.clone();
        self.covers_button
            .connect_clicked(move |_| ui.refresh_covers());

        let ui = self.clone();
        self.cover_cancel_button.connect_clicked(move |button| {
            ui.cover_cancel.borrow().store(true, Ordering::Relaxed);
            button.set_sensitive(false);
            ui.cover_progress_current
                .set_label(i18n::tr(ui.lang(), "cancelling_covers"));
        });

        let ui = self.clone();
        self.sidebar_toggle.connect_toggled(move |button| {
            ui.sidebar_revealer.set_reveal_child(button.is_active());
        });

        let ui = self.clone();
        self.category_list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let filters = [
                Filter::All,
                Filter::Steam,
                Filter::Epic,
                Filter::Local,
                Filter::Fixed,
            ];
            let index = row.index().clamp(0, filters.len() as i32 - 1) as usize;
            let filter = filters[index];
            ui.state.borrow_mut().filter = filter;
            ui.filter_label.set_label(filter.title(ui.lang()));
            ui.rebuild();
        });

        let ui = self.clone();
        self.view_group.connect_active_name_notify(move |group| {
            let mode = match group.active_name().as_deref() {
                Some("list") => ViewMode::List,
                _ => ViewMode::Grid,
            };
            let mut state = ui.state.borrow_mut();
            state.settings.view_mode = mode;
            let dirs = state.dirs.clone();
            drop(state);
            if let Err(error) =
                settings::save_settings(&dirs.settings_file(), &ui.state.borrow().settings)
            {
                tracing::error!("could not save settings: {error}");
            }
            ui.view_stack.set_visible_child_name(mode.name());
            if mode == ViewMode::List {
                ui.rebuild();
            }
        });

        let ui = self.clone();
        self.preferences_button.connect_clicked(move |_| {
            ui.menu_popover.set_visible(false);
            dialogs::open_settings(ui.clone());
        });
        let window = self.window.clone();
        self.about_button
            .connect_clicked(move |_| show_about(&window));
        let application = self.window.application();
        self.quit_button.connect_clicked(move |_| {
            if let Some(application) = &application {
                application.quit();
            }
        });

        let ui = self.clone();
        self.window.connect_close_request(move |_| {
            let state = ui.state.borrow();
            if let Err(error) =
                settings::save_settings(&state.dirs.settings_file(), &state.settings)
            {
                tracing::error!("could not save settings: {error}");
            }
            if let Err(error) = state.library.save() {
                tracing::error!("could not save library: {error}");
            }
            glib::Propagation::Proceed
        });
    }

    pub fn rebuild(self: &Rc<Self>) {
        self.sync_tiles();

        // Filtering and sorting happen on the existing widgets: switching
        // category or searching never destroys a tile or re-decodes a cover.
        let weak = Rc::downgrade(self);
        self.flow.set_filter_func(move |child| {
            let Some(ui) = weak.upgrade() else {
                return true;
            };
            let id = child_game_id(child);
            let state = ui.state.borrow();
            let Some(game) = state.library.game(&id) else {
                return false;
            };
            if game.hidden {
                return false;
            }
            let source_ok = match state.filter {
                Filter::All => true,
                Filter::Steam => game.source == Source::Steam,
                Filter::Epic => game.source == Source::Epic,
                Filter::Local => game.source == Source::Local,
                Filter::Fixed => game.online_fix,
            };
            let needle = state.search.to_lowercase();
            source_ok && (needle.is_empty() || game.name.to_lowercase().contains(&needle))
        });

        let weak = Rc::downgrade(self);
        self.flow.set_sort_func(move |a, b| {
            let Some(ui) = weak.upgrade() else {
                return gtk::Ordering::Equal;
            };
            let state = ui.state.borrow();
            let key = |child: &gtk::FlowBoxChild| {
                let id = child_game_id(child);
                state
                    .library
                    .game(&id)
                    .map(|game| (game.last_played, game.added, game.name.to_lowercase()))
            };
            match (key(a), key(b)) {
                (Some(ka), Some(kb)) => {
                    match kb.0.cmp(&ka.0).then(kb.1.cmp(&ka.1)).then(ka.2.cmp(&kb.2)) {
                        std::cmp::Ordering::Less => gtk::Ordering::Smaller,
                        std::cmp::Ordering::Greater => gtk::Ordering::Larger,
                        std::cmp::Ordering::Equal => gtk::Ordering::Equal,
                    }
                }
                (Some(_), None) => gtk::Ordering::Smaller,
                (None, Some(_)) => gtk::Ordering::Larger,
                (None, None) => gtk::Ordering::Equal,
            }
        });

        let (visible_games, mode) = {
            let state = self.state.borrow();
            let needle = state.search.to_lowercase();
            let games: Vec<Game> = state
                .library
                .games()
                .iter()
                .filter(|game| !game.hidden)
                .filter(|game| match state.filter {
                    Filter::All => true,
                    Filter::Steam => game.source == Source::Steam,
                    Filter::Epic => game.source == Source::Epic,
                    Filter::Local => game.source == Source::Local,
                    Filter::Fixed => game.online_fix,
                })
                .filter(|game| needle.is_empty() || game.name.to_lowercase().contains(&needle))
                .cloned()
                .collect();
            (games, state.settings.view_mode)
        };

        for (_, handle) in self.list_covers.borrow_mut().drain() {
            handle.generation.fetch_add(1, Ordering::SeqCst);
        }
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        if mode == ViewMode::List {
            let dirs = self.state.borrow().dirs.clone();
            for game in &visible_games {
                self.list.append(&make_row(self, game, &dirs));
            }
        }

        let count = visible_games.len();
        let lang = self.lang();
        self.status.set_title(if count == 0 {
            i18n::tr(lang, "no_games")
        } else {
            i18n::tr(lang, "no_matches")
        });
        self.stack
            .set_visible_child_name(if count == 0 { "empty" } else { "games" });
        self.view_stack.set_visible_child_name(mode.name());
        self.queue_cover_loads();
    }

    /// Adds/removes tiles only when the library actually changes.
    fn sync_tiles(self: &Rc<Self>) {
        use std::collections::HashSet;

        let games: Vec<Game> = self
            .state
            .borrow()
            .library
            .games()
            .iter()
            .filter(|game| !game.hidden)
            .cloned()
            .collect();
        let ids: HashSet<String> = games.iter().map(|game| game.id.clone()).collect();

        let stale: Vec<String> = self
            .tiles
            .borrow()
            .keys()
            .filter(|id| !ids.contains(*id))
            .cloned()
            .collect();
        for id in stale {
            if let Some(tile) = self.tiles.borrow_mut().remove(&id) {
                // Stop any animation worker still streaming a tile that is gone.
                tile.generation.fetch_add(1, Ordering::SeqCst);
                self.flow.remove(&tile.child);
            }
        }

        for game in games {
            if self.tiles.borrow().contains_key(&game.id) {
                self.update_tile(&game.id);
                continue;
            }
            let child = make_tile(self, &game);
            self.flow.append(&child);
        }
    }
    /// Loads covers one by one through a job scheduler, a few per main-loop
    /// tick after the window appeared, so startup never blocks on decoding
    /// dozens of images.
    pub fn queue_cover_loads(self: &Rc<Self>) {
        let batch: Vec<(String, PathBuf, bool)> = {
            let state = self.state.borrow();
            let animated_setting = state.settings.cover_type == CoverType::Animated;
            let tiles = self.tiles.borrow();
            let mut pending: Vec<(String, PathBuf, bool)> = Vec::new();
            for (id, tile) in tiles.iter() {
                if tile.cover_path.borrow().is_some() {
                    continue;
                }
                let Some(game) = state.library.game(id) else {
                    continue;
                };
                let Some(path) = cover_path_for(&state.dirs, game, animated_setting) else {
                    continue;
                };
                let animated = animated_setting && animated::is_animated_path(&path);
                pending.push((id.clone(), path, animated));
                if pending.len() >= 4 {
                    break;
                }
            }
            pending
        };
        if batch.is_empty() {
            return;
        }
        for (id, path, animated) in batch {
            self.load_cover(&id, path, animated);
        }
        let ui = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || {
            ui.queue_cover_loads()
        });
    }

    /// Refreshes a single tile in place. Saving a game or downloading one
    /// cover must not rebuild and re-decode every cover in the library.
    pub fn update_tile(self: &Rc<Self>, game_id: &str) {
        let (game, animated, dirs) = {
            let state = self.state.borrow();
            let Some(game) = state.library.game(game_id).cloned() else {
                return;
            };
            (
                game,
                state.settings.cover_type == CoverType::Animated,
                state.dirs.clone(),
            )
        };
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles.get(game_id) else {
            drop(tiles);
            self.rebuild();
            return;
        };
        tile.name.set_label(&game.name);
        drop(tiles);

        let desired = cover_path_for(&dirs, &game, animated);
        let animated = animated
            && desired
                .as_ref()
                .is_some_and(|path| animated::is_animated_path(path));
        match desired {
            Some(path) => self.load_cover(game_id, path, animated),
            None => self.clear_cover(game_id),
        }
    }

    /// Forces a tile to reload its cover even when the file path is unchanged.
    /// Cover files are named by game id and kind, so picking a different cover
    /// of the same kind overwrites the same path.
    pub fn reload_cover_tile(self: &Rc<Self>, game_id: &str) {
        {
            let tiles = self.tiles.borrow();
            if let Some(tile) = tiles.get(game_id) {
                *tile.cover_path.borrow_mut() = None;
                tile.animated.set(false);
                tile.generation.fetch_add(1, Ordering::SeqCst);
                let file: Option<&gio::File> = None;
                tile.picture.set_file(file);
                let texture: Option<&gtk::gdk::Texture> = None;
                tile.picture.set_paintable(texture);
            }
        }
        self.update_tile(game_id);
    }

    /// Loads (or reloads) the cover of one tile. Static covers are handed to
    /// `GtkPicture` which loads them asynchronously; animated covers are
    /// streamed from a worker thread.
    pub fn load_cover(self: &Rc<Self>, game_id: &str, path: PathBuf, animated: bool) {
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles.get(game_id) else {
            return;
        };
        let same = {
            let current = tile.cover_path.borrow();
            current.as_ref() == Some(&path) && tile.animated.get() == animated
        };
        if same {
            return;
        }
        *tile.cover_path.borrow_mut() = Some(path.clone());
        tile.animated.set(animated);
        let generation = animated::invalidate(&tile.generation);
        if animated {
            let file: Option<&gio::File> = None;
            tile.picture.set_file(file);
            let texture: Option<&gtk::gdk::Texture> = None;
            tile.picture.set_paintable(texture);
            let (width, height) = cover_dims(self);
            animated::spawn(
                game_id.to_string(),
                path,
                tile.generation.clone(),
                generation,
                self.tx.clone(),
                width,
                height,
            );
        } else {
            // Clear any frame left by an animation before loading the file;
            // setting a paintable afterwards would cancel the file loading.
            let texture: Option<&gtk::gdk::Texture> = None;
            tile.picture.set_paintable(texture);
            tile.picture.set_file(Some(&gio::File::for_path(&path)));
        }
    }

    /// Clears the picture of a tile and restores the placeholder icon.
    fn clear_cover(self: &Rc<Self>, game_id: &str) {
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles.get(game_id) else {
            return;
        };
        if tile.cover_path.borrow().is_none() {
            return;
        }
        *tile.cover_path.borrow_mut() = None;
        tile.animated.set(false);
        tile.generation.fetch_add(1, Ordering::SeqCst);
        let file: Option<&gio::File> = None;
        tile.picture.set_file(file);
        let texture: Option<&gtk::gdk::Texture> = None;
        tile.picture.set_paintable(texture);
    }

    /// Shows the lifecycle state as a full-cover overlay with a short fade.
    fn set_tile_status(&self, game_id: &str, status: GameStatus) {
        let lang = self.lang();
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles.get(game_id) else {
            return;
        };
        if let Some(id) = tile.status_fade.borrow_mut().take() {
            id.remove();
        }
        let (text, css, spinner) = match status {
            GameStatus::Idle => (None, "", false),
            GameStatus::Launching => (
                Some(match lang {
                    Lang::It => "AVVIO IN CORSO",
                    Lang::En => "LAUNCHING",
                }),
                "status-launching",
                true,
            ),
            GameStatus::Running => (
                Some(match lang {
                    Lang::It => "IN GIOCO",
                    Lang::En => "IN GAME",
                }),
                "status-running",
                false,
            ),
            GameStatus::Stopping => (
                Some(match lang {
                    Lang::It => "CHIUSURA IN CORSO",
                    Lang::En => "STOPPING",
                }),
                "status-stopping",
                false,
            ),
            GameStatus::Error => (
                Some(match lang {
                    Lang::It => "ERRORE DI AVVIO",
                    Lang::En => "LAUNCH ERROR",
                }),
                "status-error",
                false,
            ),
        };
        for class in [
            "status-launching",
            "status-running",
            "status-stopping",
            "status-error",
        ] {
            tile.status_overlay.remove_css_class(class);
        }
        if !css.is_empty() {
            tile.status_overlay.add_css_class(css);
        }
        tile.status_label.set_label(text.unwrap_or(""));
        if spinner {
            tile.status_spinner.set_visible(true);
            tile.status_spinner.start();
        } else {
            tile.status_spinner.stop();
            tile.status_spinner.set_visible(false);
        }

        let overlay = tile.status_overlay.clone();
        let fade = tile.status_fade.clone();
        let fade_inner = fade.clone();
        let start = overlay.opacity();
        let target = if text.is_some() { 1.0 } else { 0.0 };
        if target > start && !overlay.is_visible() {
            overlay.set_visible(true);
        }
        let mut step = 0u32;
        let frames = 6u32;
        let id = glib::timeout_add_local(Duration::from_millis(33), move || {
            step += 1;
            let progress = (step as f64 / frames as f64).min(1.0);
            overlay.set_opacity(start + (target - start) * progress);
            if step >= frames {
                if target == 0.0 {
                    overlay.set_visible(false);
                }
                *fade_inner.borrow_mut() = None;
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *fade.borrow_mut() = Some(id);
    }

    /// Advances the lifecycle state based on real process checks.
    fn sweep_running(self: &Rc<Self>) {
        let mut transitions: Vec<(String, GameStatus)> = Vec::new();
        {
            let mut state = self.state.borrow_mut();
            let mut done: Vec<String> = Vec::new();
            for (id, tracked) in state.running.iter_mut() {
                let root_running = tracked
                    .root
                    .as_ref()
                    .is_some_and(|root| util::process_running_under(root));
                let top_alive = tracked.pid.is_some_and(util::pid_alive);
                match tracked.status {
                    GameStatus::Launching => {
                        if root_running {
                            tracked.status = GameStatus::Running;
                            transitions.push((id.clone(), GameStatus::Running));
                        } else if tracked.store_launch {
                            if tracked
                                .launched_at
                                .is_some_and(|at| at.elapsed() > Duration::from_secs(60))
                            {
                                tracked.status = GameStatus::Error;
                                transitions.push((id.clone(), GameStatus::Error));
                            }
                        } else if !top_alive {
                            tracked.status = GameStatus::Error;
                            transitions.push((id.clone(), GameStatus::Error));
                        }
                    }
                    GameStatus::Running => {
                        if !root_running && !top_alive {
                            tracked.status = GameStatus::Stopping;
                            transitions.push((id.clone(), GameStatus::Stopping));
                        }
                    }
                    GameStatus::Stopping => {
                        if !root_running {
                            tracked.status = GameStatus::Idle;
                            transitions.push((id.clone(), GameStatus::Idle));
                        }
                    }
                    GameStatus::Idle | GameStatus::Error => {}
                }
                if tracked.status == GameStatus::Idle {
                    done.push(id.clone());
                }
            }
            for id in done {
                state.running.remove(&id);
            }
        }
        for (id, status) in transitions {
            self.set_tile_status(&id, status);
        }
    }

    pub fn setup_monitors(self: &Rc<Self>) {
        let mut paths = Vec::new();
        {
            let state = self.state.borrow();
            paths.extend(state.settings.local_library_dirs.clone());
            for root in launcherx_core::import::steam::steam_roots() {
                let steamapps = root.join("steamapps");
                if steamapps.is_dir() {
                    paths.push(steamapps);
                }
            }
            if let Some(epic) = state.settings.epic_data_dir.clone() {
                paths.push(epic);
            } else if let Some(home) = dirs::home_dir() {
                paths.push(home.join(".local/share/com.epicgames.eglv2"));
            }
        }

        let debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let mut monitors = Vec::new();
        for path in paths {
            if !path.is_dir() {
                continue;
            }
            let Ok(monitor) = gio::File::for_path(&path)
                .monitor(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            else {
                continue;
            };
            let weak = Rc::downgrade(self);
            let debounce = debounce.clone();
            let debounce_fired = debounce.clone();
            let watched = path.clone();
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(id) = debounce.borrow_mut().take() {
                    id.remove();
                }
                let weak = weak.clone();
                let watched = watched.clone();
                let fired = debounce_fired.clone();
                let id = glib::timeout_add_local(Duration::from_millis(600), move || {
                    // The callback returns Break, so GLib destroys the source.
                    // Drop our handle too: keeping it would make the next
                    // change event call remove() on an already-dead source and
                    // panic the main loop.
                    fired.borrow_mut().take();
                    let Some(ui) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    tracing::info!("change detected in {}, rescanning", watched.display());
                    ui.start_scan(true);
                    glib::ControlFlow::Break
                });
                *debounce.borrow_mut() = Some(id);
            });
            monitors.push(monitor);
        }
        self.state.borrow_mut().monitors = monitors;
    }

    pub fn queue_executable_prompts(self: &Rc<Self>, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        self.exe_prompt_queue.borrow_mut().extend(ids);
        self.exe_prompt_queue.borrow_mut().dedup();
        self.prompt_next_executable();
    }

    fn prompt_next_executable(self: &Rc<Self>) {
        if self.exe_prompt_open.get() {
            return;
        }
        let next = self.exe_prompt_queue.borrow_mut().first().cloned();
        let Some(game_id) = next else {
            return;
        };
        let exists = self
            .state
            .borrow()
            .library
            .game(&game_id)
            .is_some_and(launcherx_core::import::local::needs_executable_choice);
        if !exists {
            self.exe_prompt_queue.borrow_mut().remove(0);
            self.prompt_next_executable();
            return;
        }
        self.exe_prompt_open.set(true);
        let ui = self.clone();
        dialogs::prompt_executable_choice(ui.clone(), &game_id, move || {
            ui.exe_prompt_queue.borrow_mut().remove(0);
            ui.exe_prompt_open.set(false);
            ui.prompt_next_executable();
        });
    }

    pub fn start_scan(&self, prune: bool) {
        let settings = self.state.borrow().settings.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            tracing::info!("scanning Steam, Epic and local libraries");
            let report = import::scan_all(&settings);
            let _ = tx.send(Job::Scanned(report));
            let _ = prune;
        });
    }

    pub fn start_cover_download(self: &Rc<Self>, games: Vec<Game>, force: bool) {
        if self.cover_running.get() {
            self.toast(i18n::tr(self.lang(), "cover_update_running"));
            return;
        }
        let (dirs, configs, fallback) = {
            let state = self.state.borrow();
            (
                state.dirs.clone(),
                state.settings.providers.clone(),
                state.settings.cover_fallback,
            )
        };
        let sources_path = launcherx_core::cover_sources::sources_file(&dirs);
        let sources = launcherx_core::cover_sources::CoverSources::open(&sources_path);
        let now = util::now_unix();
        let mut seen = std::collections::HashSet::new();
        let games: Vec<Game> = games
            .into_iter()
            .filter(|game| seen.insert(game.id.clone()))
            .filter(|game| sources.should_query(&game.id, force, now))
            .collect();
        if games.is_empty() {
            self.toast(i18n::tr(self.lang(), "cover_update_nothing"));
            return;
        }
        let providers_ready = configs
            .iter()
            .any(|config| config.enabled && config.has_credentials());
        if !providers_ready && games.iter().all(|game| game.cover_url.is_none()) {
            self.toast(i18n::tr(self.lang(), "cover_no_providers"));
            return;
        }

        let total = games.len();
        self.cover_running.set(true);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cover_cancel.replace(cancel.clone());
        self.cover_cancel_button.set_sensitive(true);
        self.cover_progress.set_reveal_child(true);
        self.update_cover_progress(&CoverProgress {
            done: 0,
            total,
            found: 0,
            not_found: 0,
            errors: 0,
            current_game: None,
            current_provider: None,
            phase: CoverPhase::Searching,
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            run_cover_update(games, dirs, configs, fallback, cancel, tx);
        });
    }

    pub fn launch_game(&self, game_id: &str) {
        let state = self.state.borrow();
        let Some(game) = state.library.game(game_id).cloned() else {
            return;
        };
        let settings = state.settings.clone();
        let dirs = state.dirs.clone();
        drop(state);

        tracing::info!("launch requested: {} ({})", game.name, game.id);
        {
            let mut state = self.state.borrow_mut();
            let root = game
                .meta_path(meta::STEAM_INSTALL_DIR)
                .or_else(|| game.location());
            let store_launch = matches!(game.launch_mode, LaunchMode::Steam | LaunchMode::Epic);
            state.running.insert(
                game_id.to_string(),
                TrackedGame {
                    status: GameStatus::Launching,
                    pid: None,
                    root,
                    launched_at: Some(std::time::Instant::now()),
                    store_launch,
                },
            );
        }
        self.set_tile_status(game_id, GameStatus::Launching);
        let tx = self.tx.clone();
        let id = game.id.clone();
        let name = game.name.clone();
        std::thread::spawn(move || {
            if game.online_fix
                && let Err(error) = launch::ensure_steam(&settings)
            {
                tracing::warn!("could not ensure Steam is running: {error}");
            }
            let result = LaunchPlan::build(&game, &settings, &dirs).and_then(|plan| {
                plan.spawn(&dirs)
                    .map_err(|error| launcherx_core::launch::LaunchError::Spawn(error.to_string()))
            });
            let mut pid = None;
            let error = match result {
                Ok(p) => {
                    tracing::info!("started {name} (pid {p})");
                    pid = Some(p);
                    None
                }
                Err(error) => {
                    let message = error.to_string();
                    tracing::error!("could not start {name}: {message}");
                    Some(message)
                }
            };
            let _ = tx.send(Job::Launched {
                game_id: id,
                error,
                pid,
            });
        });
    }

    fn poll_jobs(self: &Rc<Self>) {
        let mut rx = self.rx.borrow_mut();
        let Some(receiver) = rx.as_mut() else {
            return;
        };
        // Animation frames and cover jobs must not be starved: draining a
        // few per tick at 16ms keeps animations smooth without blocking the
        // GTK main loop.
        for _ in 0..32 {
            match receiver.try_recv() {
                Ok(job) => self.handle_job(job),
                Err(_) => break,
            }
        }
    }

    fn handle_job(self: &Rc<Self>, job: Job) {
        match job {
            Job::Scanned(report) => {
                let mut state = self.state.borrow_mut();
                let stats = state.library.upsert_imported(report.games);
                let roots = state.settings.local_library_dirs.clone();
                let removed = if state.settings.scan_local {
                    state.library.prune_missing_local(&roots)
                } else {
                    0
                };
                // Drop Steam tools/runtimes that were imported before the filter
                // existed; they must not linger in the library.
                let tool_ids: Vec<String> = state
                    .library
                    .games()
                    .iter()
                    .filter(|game| game.source == Source::Steam)
                    .filter(|game| {
                        let appid = game.app_id.as_deref().unwrap_or("");
                        let dir = game.meta_str(meta::STEAM_INSTALL_DIR).unwrap_or("");
                        launcherx_core::import::steam::is_tool_or_runtime(appid, &game.name, dir)
                    })
                    .map(|game| game.id.clone())
                    .collect();
                for id in tool_ids {
                    state.library.remove(&id);
                }
                if let Err(error) = state.library.save() {
                    tracing::error!("could not save library: {error}");
                }
                let lang = i18n::resolve(state.settings.language.as_deref());
                let message = match lang {
                    Lang::It => format!(
                        "Scansione completata: {} aggiunti, {} aggiornati, {} rimossi",
                        stats.added,
                        stats.updated,
                        stats.removed + removed
                    ),
                    Lang::En => format!(
                        "Scan complete: {} added, {} updated, {} removed",
                        stats.added,
                        stats.updated,
                        stats.removed + removed
                    ),
                };
                drop(state);
                self.toast(&message);
                for warning in report.warnings.iter().take(2) {
                    self.toast(warning);
                }
                self.rebuild();
                self.sync_desktop_entries();
                let pending: Vec<String> = self
                    .state
                    .borrow()
                    .library
                    .games()
                    .iter()
                    .filter(|game| launcherx_core::import::local::needs_executable_choice(game))
                    .map(|game| game.id.clone())
                    .collect();
                self.queue_executable_prompts(pending);
            }
            Job::Message(message) => self.toast(&message),
            Job::CoverFrame(frame) => {
                if let Some(preview) = self.picker_previews.borrow().get(&frame.game_id) {
                    if preview.generation.load(Ordering::SeqCst) == frame.generation
                        && let Some(texture) = animated::texture_for(frame)
                    {
                        preview.picture.set_paintable(Some(&texture));
                    }
                    return;
                }
                if let Some(handle) = self.list_covers.borrow().get(&frame.game_id) {
                    if handle.generation.load(Ordering::SeqCst) == frame.generation
                        && let Some(texture) = animated::texture_for(frame)
                    {
                        handle.picture.set_paintable(Some(&texture));
                        handle.stack.set_visible_child_name("image");
                    }
                    return;
                }
                let tiles = self.tiles.borrow();
                if let Some(tile) = tiles.get(&frame.game_id)
                    && tile.generation.load(Ordering::SeqCst) == frame.generation
                    && let Some(texture) = animated::texture_for(frame)
                {
                    tile.picture.set_paintable(Some(&texture));
                }
            }
            Job::Cover {
                game_id,
                path,
                error,
            } => {
                let row_subtitle = if let Some(path) = path.as_ref() {
                    Some(path.display().to_string())
                } else {
                    error.as_ref().map(|error| match self.lang() {
                        Lang::It => format!("Errore copertina: {error}"),
                        Lang::En => format!("Cover error: {error}"),
                    })
                };
                let mut state = self.state.borrow_mut();
                let mut updated = false;
                if let Some(path) = path
                    && let Some(game) = state.library.game_mut(&game_id)
                {
                    game.cover = Some(path);
                    updated = true;
                }
                if updated {
                    let _ = state.library.save();
                }
                drop(state);
                if let Some(row) = self
                    .editor_cover_rows
                    .borrow()
                    .get(&game_id)
                    .and_then(glib::WeakRef::upgrade)
                    && let Some(subtitle) = row_subtitle
                {
                    row.set_subtitle(&subtitle);
                }
                if let Some(error) = error {
                    tracing::warn!("cover download for {game_id} failed: {error}");
                    let message = match self.lang() {
                        Lang::It => format!("Impossibile scaricare la copertina: {error}"),
                        Lang::En => format!("Could not download the cover: {error}"),
                    };
                    self.toast(&message);
                }
                if updated {
                    // The file name only depends on game id + cover kind, so a
                    // new manual pick often writes the same path. Clear the
                    // tile state to force GTK/the animation worker to reload
                    // the new bytes immediately instead of after a restart.
                    self.reload_cover_tile(&game_id);
                } else {
                    self.update_tile(&game_id);
                }
            }
            Job::CoverProgress(progress) => self.update_cover_progress(&progress),
            Job::CoverSummary(summary) => {
                self.cover_running.set(false);
                self.cover_cancel_button.set_sensitive(true);
                self.cover_progress.set_reveal_child(false);
                self.show_cover_summary(&summary);
            }
            Job::Launched {
                game_id,
                error,
                pid,
            } => {
                if let Some(error) = error {
                    let message = match self.lang() {
                        Lang::It => format!("Impossibile avviare il gioco: {error}"),
                        Lang::En => format!("Could not launch game: {error}"),
                    };
                    self.toast(&message);
                    if let Some(tracked) = self.state.borrow_mut().running.get_mut(&game_id) {
                        tracked.status = GameStatus::Error;
                    }
                    self.set_tile_status(&game_id, GameStatus::Error);
                    return;
                }
                let mut state = self.state.borrow_mut();
                let name = state
                    .library
                    .game(&game_id)
                    .map(|game| game.name.clone())
                    .unwrap_or_default();
                state.library.mark_played(&game_id);
                if let Some(tracked) = state.running.get_mut(&game_id) {
                    tracked.pid = pid;
                }
                let _ = state.library.save();
                drop(state);
                let message = match self.lang() {
                    Lang::It => format!("Avvio di {name}"),
                    Lang::En => format!("Launching {name}"),
                };
                self.toast(&message);
                self.rebuild();
            }
        }
    }

    /// Re-downloads covers for every game that is not protected by a manual
    /// selection. Existing files stay visible until the new cover replaces
    /// them, so refreshing does not blank the grid.
    pub fn refresh_covers(self: &Rc<Self>) {
        let (games, manual) = {
            let state = self.state.borrow();
            let sources = launcherx_core::cover_sources::CoverSources::open(
                launcherx_core::cover_sources::sources_file(&state.dirs),
            );
            let games = state.library.games().to_vec();
            let manual = games
                .iter()
                .filter(|game| sources.is_manual(&game.id))
                .count();
            (games, manual)
        };
        if games.is_empty() {
            self.toast(i18n::tr(self.lang(), "cover_update_nothing"));
            return;
        }
        if manual > 0 {
            let message = match self.lang() {
                Lang::It => format!("{manual} copertine scelte manualmente verranno conservate"),
                Lang::En => format!("{manual} manually chosen covers will be preserved"),
            };
            self.toast(&message);
        }
        self.start_cover_download(games, true);
    }

    fn show_cover_summary(self: &Rc<Self>, summary: &CoverSummary) {
        let lang = self.lang();
        let elapsed = format_duration(summary.duration, lang);
        let mut body = String::new();
        if summary.cancelled {
            body.push_str(match lang {
                Lang::It => "Operazione interrotta.\n\n",
                Lang::En => "Operation cancelled.\n\n",
            });
        }
        body.push_str(&match lang {
            Lang::It => format!(
                "Videogiochi elaborati: {}/{}\n\nCopertine trovate: {}\nCopertine non trovate: {}\nErrori: {}\n",
                summary.processed, summary.total, summary.found, summary.not_found, summary.errors
            ),
            Lang::En => format!(
                "Games processed: {}/{}\n\nCovers found: {}\nCovers not found: {}\nErrors: {}\n",
                summary.processed, summary.total, summary.found, summary.not_found, summary.errors
            ),
        });
        if !summary.sources.is_empty() {
            body.push_str(match lang {
                Lang::It => "\nFonti utilizzate:\n",
                Lang::En => "\nSources used:\n",
            });
            for (source, count) in &summary.sources {
                body.push_str(&format!("{source}: {count}\n"));
            }
        }
        body.push_str(&match lang {
            Lang::It => format!("\nDurata: {elapsed}"),
            Lang::En => format!("\nDuration: {elapsed}"),
        });
        if !summary.missing.is_empty() {
            body.push_str(match lang {
                Lang::It => "\n\nSenza copertina:\n",
                Lang::En => "\n\nWithout a cover:\n",
            });
            for (_, title) in summary.missing.iter().take(25) {
                body.push_str(&format!("• {title}\n"));
            }
            if summary.missing.len() > 25 {
                body.push_str(&match lang {
                    Lang::It => format!("… e altri {}\n", summary.missing.len() - 25),
                    Lang::En => format!("… and {} more\n", summary.missing.len() - 25),
                });
            }
        }
        let title = if summary.cancelled {
            match lang {
                Lang::It => "Aggiornamento copertine interrotto",
                Lang::En => "Cover update cancelled",
            }
        } else {
            match lang {
                Lang::It => "Aggiornamento copertine completato",
                Lang::En => "Cover update completed",
            }
        };
        let dialog = adw::AlertDialog::new(Some(title), Some(&body));
        dialog.add_response("close", i18n::tr(lang, "close"));
        if !summary.missing.is_empty() {
            dialog.add_response("retry", i18n::tr(lang, "retry_missing"));
            dialog.set_response_appearance("retry", adw::ResponseAppearance::Suggested);
        }
        let ui = self.clone();
        let missing_ids: Vec<String> = summary.missing.iter().map(|(id, _)| id.clone()).collect();
        dialog.connect_response(None, move |dialog, response| {
            dialog.close();
            if response != "retry" {
                return;
            }
            let games: Vec<Game> = {
                let state = ui.state.borrow();
                missing_ids
                    .iter()
                    .filter_map(|id| state.library.game(id).cloned())
                    .collect()
            };
            ui.start_cover_download(games, true);
        });
        dialog.present(Some(&self.window));
    }

    fn add_library_folder(self: &Rc<Self>) {
        let ui = self.clone();
        let dialog = gtk::FileDialog::builder()
            .title("Select a folder containing games")
            .modal(true)
            .build();
        dialog.select_folder(
            None::<&gtk::Window>,
            gio::Cancellable::NONE,
            move |result| match result {
                Ok(file) => {
                    if let Some(path) = file.path() {
                        let mut state = ui.state.borrow_mut();
                        if state.settings.add_local_dir(&path)
                            && let Err(error) = settings::save_settings(
                                &state.dirs.settings_file(),
                                &state.settings,
                            )
                        {
                            tracing::error!("could not save settings: {error}");
                        }
                        drop(state);
                        ui.setup_monitors();
                        ui.setup_monitors();
                        ui.start_scan(true);
                    }
                }
                Err(error) => {
                    if !error.message().to_lowercase().contains("cancel") {
                        ui.toast(&format!("Could not select folder: {error}"));
                    }
                }
            },
        );
    }
}

fn child_game_id(child: &gtk::FlowBoxChild) -> String {
    child.widget_name().to_string()
}

struct CoverTally {
    done: usize,
    total: usize,
    found: usize,
    not_found: usize,
    errors: usize,
}

fn emit_cover_progress(
    tx: &jobs::Sender,
    tally: &CoverTally,
    current_game: Option<&str>,
    current_provider: Option<&str>,
    phase: CoverPhase,
) {
    let _ = tx.send(Job::CoverProgress(CoverProgress {
        done: tally.done,
        total: tally.total,
        found: tally.found,
        not_found: tally.not_found,
        errors: tally.errors,
        current_game: current_game.map(str::to_string),
        current_provider: current_provider.map(str::to_string),
        phase,
    }));
}

fn run_cover_update(
    games: Vec<Game>,
    dirs: AppDirs,
    configs: Vec<launcherx_core::providers::ProviderConfig>,
    fallback: bool,
    cancel: Arc<AtomicBool>,
    tx: jobs::Sender,
) {
    use launcherx_core::cover_sources::{self, CoverOutcome};
    use launcherx_core::providers::{self, ProviderEvent};

    let started = std::time::Instant::now();
    let total = games.len();
    let mut tally = CoverTally {
        done: 0,
        total,
        found: 0,
        not_found: 0,
        errors: 0,
    };
    let mut sources_used: BTreeMap<String, usize> = BTreeMap::new();
    let mut missing: Vec<(String, String)> = Vec::new();
    let mut cancelled = false;
    let providers_ready = configs
        .iter()
        .any(|config| config.enabled && config.has_credentials());
    if !providers_ready {
        tracing::warn!("cover update started without any usable provider");
    }

    emit_cover_progress(&tx, &tally, None, None, CoverPhase::Searching);

    for game in games {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        // The user may have picked a manual cover while a previous game was
        // being processed. Never overwrite it.
        let manual_now = || {
            cover_sources::CoverSources::open(cover_sources::sources_file(&dirs))
                .is_manual(&game.id)
        };
        if manual_now() {
            tally.done += 1;
            emit_cover_progress(&tx, &tally, Some(&game.name), None, CoverPhase::Searching);
            continue;
        }
        let mut active_provider: Option<String> = None;
        emit_cover_progress(&tx, &tally, Some(&game.name), None, CoverPhase::Searching);
        let search_game = providers::cover_search_game(&game);
        let result =
            providers::fetch_with_fallback(&search_game, &configs, fallback, &cancel, |event| {
                if let ProviderEvent::Started(kind) = event {
                    active_provider = Some(kind.label().to_string());
                    emit_cover_progress(
                        &tx,
                        &tally,
                        Some(&game.name),
                        active_provider.as_deref(),
                        CoverPhase::Searching,
                    );
                }
            });

        // Stop before starting another download: cancellation must not launch
        // new work just because the previous request had already completed.
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }

        let mut got_cover = false;
        if let Some(candidate) = result.candidate.as_ref() {
            if manual_now() {
                // A manual cover was chosen during the search: keep it.
                got_cover = true;
            } else {
                emit_cover_progress(
                    &tx,
                    &tally,
                    Some(&game.name),
                    Some(candidate.provider.label()),
                    CoverPhase::Downloading,
                );
                match providers::download_candidate(candidate, &game, &dirs) {
                    Ok(path) => {
                        tally.found += 1;
                        got_cover = true;
                        *sources_used
                            .entry(candidate.provider.label().to_string())
                            .or_default() += 1;
                        cover_sources::record_download(
                            &dirs,
                            &game.id,
                            candidate.provider,
                            &candidate.url,
                            &path,
                            &candidate.resource_id,
                        );
                        let _ = tx.send(Job::Cover {
                            game_id: game.id.clone(),
                            path: Some(path),
                            error: None,
                        });
                    }
                    Err(error) => {
                        tally.errors += 1;
                        cover_sources::record_outcome(&dirs, &game.id, CoverOutcome::Error);
                        tracing::warn!(
                            "cover download failed game={:?} provider={} reason={}",
                            game.name,
                            candidate.provider,
                            error
                        );
                        let _ = tx.send(Job::Cover {
                            game_id: game.id.clone(),
                            path: None,
                            error: Some(error.to_string()),
                        });
                    }
                }
            }
        } else if let Some(url) = game.cover_url.as_ref() {
            // Epic catalog art is a direct URL and does not belong to a
            // provider; it is the last automatic fallback.
            match covers::download_url(url, &game, &dirs) {
                Ok(path) => {
                    tally.found += 1;
                    got_cover = true;
                    *sources_used.entry("Epic Games".to_string()).or_default() += 1;
                    let _ = tx.send(Job::Cover {
                        game_id: game.id.clone(),
                        path: Some(path),
                        error: None,
                    });
                }
                Err(error) => {
                    tally.errors += 1;
                    cover_sources::record_outcome(&dirs, &game.id, CoverOutcome::Error);
                    tracing::warn!(
                        "catalog cover download failed game={:?} reason={}",
                        game.name,
                        error
                    );
                    let _ = tx.send(Job::Cover {
                        game_id: game.id.clone(),
                        path: None,
                        error: Some(error.to_string()),
                    });
                }
            }
        } else if !providers_ready {
            // No enabled provider has credentials: this is a configuration
            // error, not a "no cover exists" result.
            tally.errors += 1;
            cover_sources::record_outcome(&dirs, &game.id, CoverOutcome::Error);
        } else if result.has_errors() {
            // Do not turn a failed request into a quiet "not found".
            tally.errors += 1;
            cover_sources::record_outcome(&dirs, &game.id, CoverOutcome::Error);
        } else {
            tally.not_found += 1;
            cover_sources::record_outcome(&dirs, &game.id, CoverOutcome::NotFound);
        }

        if !got_cover {
            missing.push((game.id.clone(), game.name.clone()));
        }
        tally.done += 1;
        emit_cover_progress(
            &tx,
            &tally,
            Some(&game.name),
            active_provider.as_deref(),
            CoverPhase::Searching,
        );

        // Be gentle with public APIs (MobyGames allows one request per second)
        // without ever blocking the GTK main loop.
        if tally.done < total && !cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(350));
        }
    }

    let _ = tx.send(Job::CoverSummary(CoverSummary {
        total,
        processed: tally.done,
        found: tally.found,
        not_found: tally.not_found,
        errors: tally.errors,
        sources: sources_used,
        missing,
        duration: started.elapsed(),
        cancelled,
    }));
}

fn format_duration(duration: Duration, lang: Lang) -> String {
    let seconds = duration.as_secs();
    let minutes = seconds / 60;
    let seconds = seconds % 60;
    match lang {
        Lang::It => {
            if minutes > 0 {
                format!("{minutes} minuti e {seconds} secondi")
            } else {
                format!("{seconds} secondi")
            }
        }
        Lang::En => {
            if minutes > 0 {
                format!("{minutes}m {seconds}s")
            } else {
                format!("{seconds}s")
            }
        }
    }
}

fn make_tile(ui: &Rc<Ui>, game: &Game) -> gtk::FlowBoxChild {
    let (width, height) = cover_dims(ui);
    let lang = ui.lang();
    let button = gtk::Button::builder()
        .css_classes(["card"])
        .tooltip_text(i18n::tr(lang, "tile_tooltip"))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .build();
    button.set_widget_name(&game.id);

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .build();

    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .width_request(width)
        .height_request(height)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["grid-cover"])
        .build();
    let placeholder = gtk::Image::builder()
        .icon_name("input-gaming-symbolic")
        .icon_size(gtk::IconSize::Large)
        .width_request(width)
        .height_request(height)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["grid-cover"])
        .build();
    let play_icon = gtk::Image::builder()
        .icon_name("media-playback-start-symbolic")
        .pixel_size(56)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["hover-play"])
        .build();
    let hover = gtk::Box::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["hover-overlay"])
        .build();

    // Full-cover state overlay: tinted background + centered label/spinner.
    let tint = gtk::Box::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .build();
    let status_label = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["status-label"])
        .build();
    let status_spinner = gtk::Spinner::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["status-spinner"])
        .build();
    let status_overlay = gtk::Overlay::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["status-overlay"])
        .child(&tint)
        .build();
    status_overlay.add_overlay(&status_label);
    status_overlay.add_overlay(&status_spinner);
    status_overlay.set_visible(false);

    let cover_stack = gtk::Overlay::builder().child(&picture).build();
    cover_stack.add_overlay(&placeholder);
    cover_stack.add_overlay(&hover);
    cover_stack.add_overlay(&play_icon);
    cover_stack.add_overlay(&status_overlay);
    // Show the placeholder only while no cover has been decoded; GtkPicture
    // loads static files asynchronously and reports the result via `paintable`.
    let placeholder_ref = placeholder.clone();
    picture.connect_paintable_notify(move |pic| {
        placeholder_ref.set_visible(pic.paintable().is_none());
    });
    box_.append(&cover_stack);

    // Name: padded container with a scrolling title that only moves when the
    // text does not fit inside the padded area.
    let name = gtk::Label::builder()
        .label(&game.name)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .css_classes(["dim-label"])
        .build();
    let name_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .propagate_natural_width(false)
        .child(&name)
        .build();
    let name_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .margin_top(4)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    name_box.append(&name_scroll);
    box_.append(&name_box);

    button.set_child(Some(&box_));

    // Marquee: scroll the title when it does not fit the tile.
    let marquee = Rc::new(RefCell::new(None::<glib::SourceId>));
    let name_weak = name.downgrade();
    let scroll_weak = name_scroll.downgrade();
    let motion = gtk::EventControllerMotion::new();
    {
        let marquee = marquee.clone();
        let scroll_weak = scroll_weak.clone();
        motion.connect_enter(move |_, _, _| {
            let (Some(name), Some(scroll)) = (name_weak.upgrade(), scroll_weak.upgrade()) else {
                return;
            };
            let range = (name.layout().pixel_size().0 - scroll.width()).max(0) as f64;
            if range > 2.0 {
                #[derive(Clone, Copy)]
                enum Phase {
                    Scrolling,
                    EndPause,
                    LoopPause,
                }
                const FRAME_MS: u64 = 33;
                const END_PAUSE_TICKS: u32 = 60; // ~2 s reading the end
                const LOOP_PAUSE_TICKS: u32 = 15; // ~0.5 s after the reset

                let phase = Rc::new(Cell::new(Phase::Scrolling));
                let ticks = Rc::new(Cell::new(0u32));
                let scroll_weak = scroll_weak.clone();
                let id = glib::timeout_add_local(Duration::from_millis(FRAME_MS), move || {
                    let Some(scroll) = scroll_weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let hadj = scroll.hadjustment();
                    let tick = ticks.get() + 1;
                    ticks.set(tick);
                    match phase.get() {
                        Phase::Scrolling => {
                            let next = hadj.value() + 1.0;
                            if next >= range {
                                hadj.set_value(range);
                                phase.set(Phase::EndPause);
                                ticks.set(0);
                            } else {
                                hadj.set_value(next);
                            }
                        }
                        Phase::EndPause => {
                            if tick >= END_PAUSE_TICKS {
                                hadj.set_value(0.0);
                                phase.set(Phase::LoopPause);
                                ticks.set(0);
                            }
                        }
                        Phase::LoopPause => {
                            if tick >= LOOP_PAUSE_TICKS {
                                phase.set(Phase::Scrolling);
                                ticks.set(0);
                            }
                        }
                    }
                    glib::ControlFlow::Continue
                });
                *marquee.borrow_mut() = Some(id);
            }
        });
    }
    {
        let marquee = marquee.clone();
        motion.connect_leave(move |_| {
            if let Some(id) = marquee.borrow_mut().take() {
                id.remove();
            }
            if let Some(scroll) = scroll_weak.upgrade() {
                scroll.hadjustment().set_value(0.0);
            }
        });
    }
    button.add_controller(motion);

    // A legacy controller in the capture phase sees the raw button press
    // before GtkButton/GtkListBoxRow consume it, so mouse actions are reliable.
    let controller = gtk::EventControllerLegacy::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let press_ui = ui.clone();
    let press_id = game.id.clone();
    controller.connect_event(move |_, event| {
        if event.event_type() == gtk::gdk::EventType::ButtonPress
            && let Some(button) = event.downcast_ref::<gtk::gdk::ButtonEvent>()
        {
            match button.button() {
                1 => {
                    tracing::info!("tile left-click: launching {press_id}");
                    press_ui.launch_game(&press_id);
                    return glib::Propagation::Stop;
                }
                3 => {
                    tracing::info!("tile right-click: editing {press_id}");
                    dialogs::open_editor(press_ui.clone(), &press_id);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        glib::Propagation::Proceed
    });
    button.add_controller(controller);

    // Single clamp like Cartridges: no visible nested container on hover.
    let clamp = adw::Clamp::builder()
        .child(&button)
        .maximum_size(width)
        .build();
    clamp.set_unit(adw::LengthUnit::Px);

    let child = gtk::FlowBoxChild::new();
    child.set_widget_name(&game.id);
    child.set_child(Some(&clamp));

    // Keep a handle so a single game can be refreshed without rebuilding the
    // whole grid (which would re-decode every cover).
    ui.tiles.borrow_mut().insert(
        game.id.clone(),
        TileHandle {
            child: child.clone(),
            picture,
            name: name.clone(),
            status_overlay: status_overlay.clone(),
            status_label: status_label.clone(),
            status_spinner: status_spinner.clone(),
            status_fade: Rc::new(RefCell::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            cover_path: RefCell::new(None),
            animated: Cell::new(false),
        },
    );
    child
}

fn make_row(ui: &Rc<Ui>, game: &Game, dirs: &AppDirs) -> gtk::ListBoxRow {
    let lang = ui.lang();
    let (tw, th) = list_thumb_dims();
    let row = gtk::ListBoxRow::builder()
        .activatable(false)
        .css_classes(["game-row"])
        .build();
    row.set_widget_name(&game.id);

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();

    // Fixed 2:3 cover slot. AdwClamp caps *both* the minimum and the natural
    // width at tw: a plain GtkBox inherits the image's natural size, which made
    // square/odd covers allocate a wider slot and shifted every title.
    let cover_slot = adw::Clamp::builder()
        .maximum_size(tw)
        .width_request(tw)
        .height_request(th)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .css_classes(["game-row-cover"])
        .build();
    cover_slot.set_unit(adw::LengthUnit::Px);
    cover_slot.set_overflow(gtk::Overflow::Hidden);

    let spinner = gtk::Spinner::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["game-row-spinner"])
        .build();
    spinner.start();
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .can_shrink(true)
        .hexpand(false)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .build();
    let placeholder = gtk::Box::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .css_classes(["game-row-placeholder"])
        .build();
    let ph_icon = gtk::Image::builder()
        .icon_name("input-gaming-symbolic")
        .pixel_size((th / 3).max(16))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    placeholder.append(&ph_icon);
    let cover_stack = gtk::Stack::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .build();
    cover_stack.add_named(&spinner, Some("loading"));
    cover_stack.add_named(&picture, Some("image"));
    cover_stack.add_named(&placeholder, Some("placeholder"));
    cover_slot.set_child(Some(&cover_stack));
    box_.append(&cover_slot);

    // The list view has no row-wide click handler: only the cover and the
    // explicit action buttons react. This lets the play/edit buttons work and
    // prevents a click on "edit" from launching the game.
    cover_slot.set_cursor_from_name(Some("pointer"));
    let cover_controller = gtk::EventControllerLegacy::new();
    cover_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let cover_ui = ui.clone();
    let cover_id = game.id.clone();
    cover_controller.connect_event(move |_, event| {
        if event.event_type() == gtk::gdk::EventType::ButtonPress
            && let Some(button) = event.downcast_ref::<gtk::gdk::ButtonEvent>()
        {
            match button.button() {
                1 => {
                    tracing::info!("list cover left-click: launching {cover_id}");
                    cover_ui.launch_game(&cover_id);
                    return glib::Propagation::Stop;
                }
                3 => {
                    tracing::info!("list cover right-click: editing {cover_id}");
                    dialogs::open_editor(cover_ui.clone(), &cover_id);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        glib::Propagation::Proceed
    });
    cover_slot.add_controller(cover_controller);

    let animated_setting = ui.state.borrow().settings.cover_type == CoverType::Animated;
    let desired = cover_path_for(dirs, game, animated_setting);
    let animated = animated_setting
        && desired
            .as_ref()
            .is_some_and(|path| animated::is_animated_path(path));
    match desired {
        Some(path) if animated => {
            cover_stack.set_visible_child_name("loading");
            let generation = Arc::new(AtomicU64::new(0));
            let my_generation = animated::invalidate(&generation);
            let key = format!("list:{}", game.id);
            ui.list_covers.borrow_mut().insert(
                key.clone(),
                ListCoverHandle {
                    picture: picture.clone(),
                    stack: cover_stack.clone(),
                    generation: generation.clone(),
                },
            );
            animated::spawn_with_fps_limit(
                key,
                path,
                generation,
                my_generation,
                ui.tx.clone(),
                tw,
                th,
                4,
            );
            // If decoding fails, never leave the row on an endless spinner.
            let stack_weak = cover_stack.downgrade();
            let pic_weak = picture.downgrade();
            glib::timeout_add_local_once(Duration::from_secs(2), move || {
                if let (Some(stack), Some(pic)) = (stack_weak.upgrade(), pic_weak.upgrade())
                    && pic.paintable().is_none()
                {
                    stack.set_visible_child_name("placeholder");
                }
            });
        }
        Some(path) => {
            cover_stack.set_visible_child_name("loading");
            // Connect BEFORE set_file: for cached files the paintable can be set
            // synchronously inside set_file, otherwise the notify is missed.
            let stack_weak = cover_stack.downgrade();
            picture.connect_paintable_notify(move |pic| {
                let Some(stack) = stack_weak.upgrade() else {
                    return;
                };
                let page = if pic.paintable().is_some() {
                    "image"
                } else {
                    "placeholder"
                };
                stack.set_visible_child_name(page);
            });
            picture.set_file(Some(&gio::File::for_path(&path)));
            // Safety net: never leave a row stuck on the spinner.
            let stack_weak = cover_stack.downgrade();
            let pic_weak = picture.downgrade();
            glib::timeout_add_local_once(Duration::from_secs(2), move || {
                if let (Some(stack), Some(pic)) = (stack_weak.upgrade(), pic_weak.upgrade()) {
                    let page = if pic.paintable().is_some() {
                        "image"
                    } else {
                        "placeholder"
                    };
                    stack.set_visible_child_name(page);
                }
            });
        }
        None => cover_stack.set_visible_child_name("placeholder"),
    }

    let labels = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .build();
    let title = gtk::Label::builder()
        .label(&game.name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .lines(1)
        .css_classes(["game-row-title", "title-4"])
        .build();
    let meta = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let store_icon = gtk::Image::builder()
        .icon_name(source_icon(game.source))
        .pixel_size(14)
        .valign(gtk::Align::Center)
        .css_classes(["game-row-store-icon"])
        .build();
    let subtitle = gtk::Label::builder()
        .label(game.source.label())
        .xalign(0.0)
        .css_classes(["game-row-subtitle", "caption", "dim-label"])
        .build();
    meta.append(&store_icon);
    meta.append(&subtitle);
    labels.append(&title);
    labels.append(&meta);
    box_.append(&labels);

    let actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::End)
        .hexpand(false)
        .valign(gtk::Align::Center)
        .css_classes(["game-row-actions"])
        .build();
    let play = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .tooltip_text(i18n::tr(lang, "play"))
        .width_request(36)
        .height_request(36)
        .css_classes(["circular", "suggested-action"])
        .valign(gtk::Align::Center)
        .build();
    let play_ui = ui.clone();
    let play_id = game.id.clone();
    play.connect_clicked(move |_| play_ui.launch_game(&play_id));
    let edit = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(i18n::tr(lang, "edit_game"))
        .width_request(36)
        .height_request(36)
        .css_classes(["flat", "circular"])
        .valign(gtk::Align::Center)
        .build();
    let edit_ui = ui.clone();
    let edit_id = game.id.clone();
    edit.connect_clicked(move |_| dialogs::open_editor(edit_ui.clone(), &edit_id));
    actions.append(&play);
    actions.append(&edit);
    box_.append(&actions);

    let clamp = adw::Clamp::builder()
        .child(&box_)
        .maximum_size(900)
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .build();
    clamp.set_unit(adw::LengthUnit::Px);
    row.set_child(Some(&clamp));
    row
}

/// Cover dimensions in the grid, scaled by the user preference.
fn cover_dims(ui: &Ui) -> (i32, i32) {
    let scale = ui.state.borrow().settings.cover_scale.clamp(0.6, 1.6);
    (
        (180.0 * scale).round() as i32,
        (270.0 * scale).round() as i32,
    )
}

/// Thumbnail dimensions in the list view.
///
/// The list has its own fixed multiplier and deliberately ignores the grid
/// cover-size preference: list covers stay large and readable even when the
/// user shrinks the grid.
fn list_thumb_dims() -> (i32, i32) {
    const LIST_COVER_MULTIPLIER: f64 = 2.0;
    (
        (56.0 * LIST_COVER_MULTIPLIER).round() as i32,
        (84.0 * LIST_COVER_MULTIPLIER).round() as i32,
    )
}

/// Symbolic/icon name for a game source (used in the list view chip).
fn source_icon(source: Source) -> &'static str {
    match source {
        Source::Steam => "steam-symbolic",
        Source::Epic => "EpicGamesLauncher",
        Source::Local => "folder-symbolic",
    }
}

/// Picks an icon name, falling back when it is missing from the icon theme.
fn icon_name(preferred: &str, fallback: &str) -> String {
    // Must be the same instance that register_icon_paths() configured.
    let found = gtk::gdk::Display::default()
        .map(|display| gtk::IconTheme::for_display(&display).has_icon(preferred))
        .unwrap_or(false);
    if found {
        preferred.to_string()
    } else {
        if preferred.ends_with("-symbolic") {
            if fallback == preferred {
                tracing::warn!("icon '{preferred}' not found in the icon theme");
            } else {
                tracing::warn!("icon '{preferred}' not found, using '{fallback}' instead");
            }
        }
        fallback.to_string()
    }
}

/// Finds a stored cover matching the requested display type, falling back to
/// the other type so a game always shows something.
fn cover_path_for(dirs: &AppDirs, game: &Game, animated: bool) -> Option<PathBuf> {
    let prefix = format!("{}-", util::slugify(&game.id));
    let wanted = if animated { "animated" } else { "static" };
    let has_kind = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(&format!("-{wanted}.")))
    };
    // Prefer the path stored in the library: it is the cover the user last
    // downloaded or picked. Directory order must not decide between two files.
    if let Some(path) = &game.cover
        && path.is_file()
        && has_kind(path)
    {
        return Some(path.clone());
    }
    let Ok(entries) = std::fs::read_dir(dirs.covers_dir()) else {
        return game.cover.clone().filter(|path| path.is_file());
    };
    let mut static_cover = None;
    let mut animated_cover = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(&prefix) {
            continue;
        }
        if name.starts_with(&format!("{prefix}animated.")) {
            animated_cover = Some(entry.path());
        } else if name.starts_with(&format!("{prefix}static.")) {
            static_cover = Some(entry.path());
        }
    }
    if animated {
        animated_cover
            .or(static_cover)
            .or_else(|| game.cover.clone().filter(|path| path.is_file()))
    } else {
        static_cover
            .or(animated_cover)
            .or_else(|| game.cover.clone().filter(|path| path.is_file()))
    }
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Makes icons shipped inside the AppImage (or the source checkout) discoverable
/// by the icon theme.
fn register_icon_paths() {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let theme = gtk::IconTheme::for_display(&display);
    if let Ok(appdir) = std::env::var("APPDIR") {
        theme.add_search_path(std::path::Path::new(&appdir).join("usr/share/icons"));
    }
    // Source checkout (cargo run): the workspace `assets/icons` directory.
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin) = exe.parent()
    {
        let assets = bin.join("../../assets/icons");
        if assets.is_dir() {
            theme.add_search_path(&assets);
        }
        // AppImage mount without APPDIR: <mount>/usr/bin -> <mount>/usr/share/icons
        let bundled = bin.join("../share/icons");
        if bundled.is_dir() {
            theme.add_search_path(&bundled);
        }
    }
}

fn show_about(window: &adw::ApplicationWindow) {
    let dialog = adw::AboutDialog::builder()
        .application_name(APP_NAME)
        .application_icon("io.github.xBh4ne.LauncherX")
        .version(launcherx_core::VERSION)
        .developer_name("xBh4ne")
        .comments("A minimal Linux launcher for Steam, Epic and DRM-free games.")
        .website("https://github.com/xBh4ne/launcher-x")
        .license_type(gtk::License::Gpl30)
        .build();
    dialog.add_credit_section(
        Some("Credits"),
        &["onlinefix-linux by ZzEdovec", "Cartridges by kramo"],
    );
    dialog.present(Some(window));
}
