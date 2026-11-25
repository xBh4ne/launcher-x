// SPDX-License-Identifier: GPL-3.0-or-later

//! Main window, game grid and background job handling.

use gio::prelude::*;
use gtk::prelude::*;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;

use launcherx_core::covers;
use launcherx_core::import;
use launcherx_core::launch::{self, LaunchPlan};
use launcherx_core::library::Library;
use launcherx_core::model::{Game, Source};
use launcherx_core::paths::AppDirs;
use launcherx_core::proton::{self, ProtonInstallation};
use launcherx_core::settings::{self, CoverType, Settings, ViewMode};
use launcherx_core::sgdb::{GridType, SgdbClient};
use launcherx_core::{APP_NAME, util};

use crate::animated;
use crate::dialogs;
use crate::jobs::{self, Job};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Steam,
    Epic,
    Local,
    Fixed,
}

impl Filter {
    fn title(self) -> &'static str {
        match self {
            Filter::All => "All games",
            Filter::Steam => "Steam",
            Filter::Epic => "Epic Games",
            Filter::Local => "Local games",
            Filter::Fixed => "Online-fix",
        }
    }
}

struct TileHandle {
    child: gtk::FlowBoxChild,
    picture: Option<gtk::Picture>,
    name: gtk::Label,
    badge: gtk::Label,
    generation: Rc<Cell<u64>>,
    cover_path: RefCell<Option<PathBuf>>,
    animated: Cell<bool>,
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
    pub tx: jobs::Sender,
    tiles: RefCell<std::collections::HashMap<String, TileHandle>>,
    rx: RefCell<Option<jobs::Receiver>>,
}

pub fn activate(application: &adw::Application, scan_on_start: bool, open_preferences: bool) {
    let started = std::time::Instant::now();
    let dirs = AppDirs::system();
    let _ = std::fs::create_dir_all(&dirs.config_dir);
    let _ = std::fs::create_dir_all(&dirs.data_dir);
    let _ = std::fs::create_dir_all(dirs.covers_dir());
    let _ = std::fs::create_dir_all(dirs.prefixes_dir());
    let _ = std::fs::create_dir_all(dirs.logs_dir());

    let loaded_settings = settings::load_settings(&dirs.settings_file());
    let loaded_library = Library::open(dirs.library_file());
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
        .label(Filter::All.title())
        .css_classes(["title"])
        .build();
    header.set_title_widget(Some(&filter_label));

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search games")
        .width_request(240)
        .build();
    let search_button = gtk::MenuButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Search games")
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
        .tooltip_text("Toggle categories")
        .active(true)
        .build();
    header.pack_start(&sidebar_toggle);

    let add_button = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add a folder of games")
        .build();
    header.pack_start(&add_button);
    let scan_button = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Rescan installed games")
        .build();
    header.pack_start(&scan_button);
    let covers_button = gtk::Button::builder()
        .icon_name("folder-pictures-symbolic")
        .tooltip_text("Refresh all covers")
        .build();
    header.pack_start(&covers_button);

    let view_group = adw::ToggleGroup::builder().build();
    for (name, icon, tooltip) in [
        ("grid", "view-grid-symbolic", "Grid view"),
        ("list", "view-list-symbolic", "List view"),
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
        .tooltip_text("Main menu")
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
        .label("Preferences")
        .css_classes(["flat"])
        .build();
    let about_button = gtk::Button::builder()
        .label("About Launcher X")
        .css_classes(["flat"])
        .build();
    let quit_button = gtk::Button::builder()
        .label("Quit")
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
    for (label, icon) in [
        ("All games", "applications-games-symbolic"),
        ("Steam", "steam-symbolic"),
        ("Epic Games", "application-games-symbolic"),
        ("Local games", "folder-symbolic"),
        ("Online-fix", "network-workgroup-symbolic"),
    ] {
        let row = adw::ActionRow::builder().title(label).build();
        row.add_prefix(&gtk::Image::builder().icon_name(icon).pixel_size(20).build());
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
        .label("Categories")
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
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["no-hover"])
        .min_children_per_line(1)
        .max_children_per_line(24)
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
        .margin_bottom(24)
        .margin_start(16)
        .margin_end(16)
        .css_classes(["boxed-list"])
        .build();
    let list_scrolled = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .child(&list)
        .build();
    let view_stack = gtk::Stack::builder().hexpand(true).build();
    view_stack.add_named(&scrolled, Some("grid"));
    view_stack.add_named(&list_scrolled, Some("list"));
    view_stack.set_visible_child_name(state.settings.view_mode.name());

    let status = adw::StatusPage::builder()
        .title("No games to show")
        .description("Add a folder of games or rescan your Steam and Epic libraries.")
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
        tx,
        tiles: RefCell::new(std::collections::HashMap::new()),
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
    ui.queue_cover_loads();
    if open_preferences {
        dialogs::open_settings(ui.clone());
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
    glib::timeout_add_local(Duration::from_millis(80), move || {
        let Some(ui) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        ui.poll_jobs();
        glib::ControlFlow::Continue
    });
}

impl Ui {
    pub fn toast(&self, message: &str) {
        self.overlay.add_toast(adw::Toast::new(message));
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
            ui.filter_label.set_label(filter.title());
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

        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        let dirs = self.state.borrow().dirs.clone();
        for game in &visible_games {
            self.list.append(&make_row(self, game, &dirs));
        }

        let count = visible_games.len();
        self.status.set_title(if count == 0 {
            "No games to show"
        } else {
            "No matches"
        });
        self.stack
            .set_visible_child_name(if count == 0 { "empty" } else { "games" });
        self.view_stack.set_visible_child_name(mode.name());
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
                self.flow.remove(&tile.child);
            }
        }

        let animated = self.state.borrow().settings.cover_type == CoverType::Animated;
        let dirs = self.state.borrow().dirs.clone();
        for game in games {
            if self.tiles.borrow().contains_key(&game.id) {
                self.update_tile(&game.id);
                continue;
            }
            let child = make_tile(self, &game, animated, &dirs);
            self.flow.append(&child);
        }
    }

    /// Loads covers one by one through the existing job queue, a few per main
    /// loop tick, so startup never blocks on decoding dozens of images.
    /// Decodes cover frames in a worker thread. The main thread only creates
    /// textures from the resulting PNG bytes, so the UI never stalls.
    pub fn queue_cover_loads(self: &Rc<Self>) {
        let games: Vec<(String, PathBuf, bool)> = self
            .state
            .borrow()
            .library
            .games()
            .iter()
            .filter_map(|game| {
                game.cover.as_ref().map(|path| {
                    (
                        game.id.clone(),
                        path.clone(),
                        path.extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| {
                                ext.eq_ignore_ascii_case("webp")
                                    || ext.eq_ignore_ascii_case("gif")
                                    || ext.eq_ignore_ascii_case("apng")
                            }),
                    )
                })
            })
            .collect();
        if games.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            use gtk::gdk_pixbuf::prelude::*;
            use gtk::gdk_pixbuf::{Pixbuf, PixbufAnimation};
            for (game_id, path, animated) in games {
                let pixbuf = if animated {
                    PixbufAnimation::from_file(&path)
                        .ok()
                        .and_then(|animation| {
                            animation.iter(None).pixbuf().scale_simple(
                                180,
                                270,
                                gtk::gdk_pixbuf::InterpType::Bilinear,
                            )
                        })
                } else {
                    Pixbuf::from_file_at_scale(&path, 180, 270, true).ok()
                };
                let Some(pixbuf) = pixbuf else { continue };
                if let Ok(png) = pixbuf.save_to_bufferv("png", &[]) {
                    let _ = tx.send(Job::CoverFrame {
                        game_id,
                        path,
                        png,
                        animated,
                    });
                }
            }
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
        let mut badges = vec![game.source.label().to_string()];
        if game.online_fix {
            badges.push("online-fix".to_string());
        }
        tile.badge.set_label(&badges.join(" · "));
        if let Some(picture) = &tile.picture
            && let Some(path) = cover_path_for(&dirs, &game, animated)
        {
            let mut current = tile.cover_path.borrow_mut();
            if current.as_ref() != Some(&path) || tile.animated.get() != animated {
                animated::apply(picture, &path, animated, &tile.generation);
                *current = Some(path);
                tile.animated.set(animated);
            }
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
            let watched = path.clone();
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(id) = debounce.borrow_mut().take() {
                    id.remove();
                }
                let weak = weak.clone();
                let watched = watched.clone();
                let id = glib::timeout_add_local(Duration::from_millis(600), move || {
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

    pub fn start_cover_download(&self, games: Vec<Game>) {
        let state = self.state.borrow();
        let key = state.settings.sgdb_key();
        let dirs = state.dirs.clone();
        let kind = match state.settings.cover_type {
            CoverType::Static => GridType::Static,
            CoverType::Animated => GridType::Animated,
        };
        let tx = self.tx.clone();
        drop(state);

        std::thread::spawn(move || {
            let client = key.and_then(|key| SgdbClient::from_key(Some(key)).ok());
            let mut first = true;
            for game in games {
                if game.has_valid_cover() {
                    continue;
                }
                if !first && client.is_some() {
                    // SteamGridDB allows roughly one request per second.
                    std::thread::sleep(Duration::from_millis(1200));
                }
                first = false;
                let result = if let Some(url) = &game.cover_url {
                    covers::download_url(url, &game, &dirs).map_err(|error| error.to_string())
                } else if let Some(client) = &client {
                    covers::fetch_for_game(client, &game, kind, &dirs)
                        .map_err(|error| error.to_string())
                } else {
                    Err("no SteamGridDB key configured".to_string())
                };
                let _ = tx.send(Job::Cover {
                    game_id: game.id.clone(),
                    path: result.as_ref().ok().cloned(),
                    error: result.err(),
                });
            }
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
            let error = match result {
                Ok(pid) => {
                    tracing::info!("started {name} (pid {pid})");
                    None
                }
                Err(error) => {
                    let message = error.to_string();
                    tracing::error!("could not start {name}: {message}");
                    Some(message)
                }
            };
            let _ = tx.send(Job::Launched { game_id: id, error });
        });
    }

    fn poll_jobs(self: &Rc<Self>) {
        let mut rx = self.rx.borrow_mut();
        let Some(receiver) = rx.as_mut() else {
            return;
        };
        for _ in 0..1 {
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
                if let Err(error) = state.library.save() {
                    tracing::error!("could not save library: {error}");
                }
                let message = format!(
                    "Scan complete: {} added, {} updated, {} removed",
                    stats.added,
                    stats.updated,
                    stats.removed + removed
                );
                drop(state);
                self.toast(&message);
                for warning in report.warnings.iter().take(2) {
                    self.toast(warning);
                }
                self.rebuild();
            }
            Job::CoverFrame {
                game_id,
                path,
                png,
                animated,
            } => {
                let tiles = self.tiles.borrow();
                if let Some(tile) = tiles.get(&game_id) {
                    if let Some(picture) = &tile.picture {
                        animated::apply_decoded(picture, &png, &tile.generation);
                        if animated {
                            // Play the real animation in a later main-loop turn:
                            // the first frame is already visible, so no wait.
                            let picture = picture.clone();
                            let generation = tile.generation.clone();
                            let source = path.clone();
                            glib::timeout_add_local_once(Duration::from_millis(1), move || {
                                animated::apply(&picture, &source, true, &generation);
                            });
                        }
                    }
                    *tile.cover_path.borrow_mut() = Some(path);
                    tile.animated.set(animated);
                }
            }
            Job::Cover {
                game_id,
                path,
                error,
            } => {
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
                if let Some(error) = error {
                    tracing::warn!("cover download for {game_id} failed: {error}");
                }
                self.update_tile(&game_id);
            }
            Job::Launched { game_id, error } => {
                if let Some(error) = error {
                    self.toast(&format!("Could not launch game: {error}"));
                    return;
                }
                let mut state = self.state.borrow_mut();
                let name = state
                    .library
                    .game(&game_id)
                    .map(|game| game.name.clone())
                    .unwrap_or_default();
                state.library.mark_played(&game_id);
                let _ = state.library.save();
                drop(state);
                self.toast(&format!("Launching {name}"));
                self.rebuild();
            }
        }
    }

    /// Drops every stored cover path and downloads them again using the
    /// currently selected cover type (static or animated).
    pub fn refresh_covers(self: &Rc<Self>) {
        let games = {
            let mut state = self.state.borrow_mut();
            for game in state.library.games_mut() {
                game.cover = None;
            }
            let _ = state.library.save();
            state.library.games().to_vec()
        };
        self.toast(&format!("Refreshing {} covers…", games.len()));
        self.rebuild();
        self.start_cover_download(games);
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

fn make_tile(ui: &Rc<Ui>, game: &Game, animated: bool, dirs: &AppDirs) -> gtk::FlowBoxChild {
    let button = gtk::Button::builder()
        .css_classes(["card"])
        .tooltip_text("Left click: play · Right click: edit")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .build();
    button.set_widget_name(&game.id);

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .build();

    let generation = Rc::new(Cell::new(0u64));
    let mut picture_for_handle = None;
    match cover_path_for(dirs, game, animated) {
        Some(path) => {
            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Cover)
                .width_request(180)
                .height_request(270)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .css_classes(["grid-cover"])
                .build();
            let _ = path; // covers are loaded asynchronously after the window appears
            box_.append(&picture);
            picture_for_handle = Some(picture);
        }
        None => {
            let placeholder = gtk::Image::builder()
                .icon_name("applications-games-symbolic")
                .icon_size(gtk::IconSize::Large)
                .width_request(180)
                .height_request(270)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .css_classes(["grid-cover"])
                .build();
            box_.append(&placeholder);
        }
    }

    let name = gtk::Label::builder()
        .label(&game.name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(18)
        .width_request(150)
        .halign(gtk::Align::Center)
        .css_classes(["dim-label"])
        .build();
    let mut badges = vec![game.source.label().to_string()];
    if game.online_fix {
        badges.push("online-fix".to_string());
    }
    let badge = gtk::Label::builder()
        .label(badges.join(" · "))
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(20)
        .width_request(150)
        .halign(gtk::Align::Center)
        .css_classes(["dim-label", "caption"])
        .build();
    box_.append(&name);
    box_.append(&badge);
    button.set_child(Some(&box_));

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
        .maximum_size(180)
        .build();
    clamp.set_unit(adw::LengthUnit::Px);

    let child = gtk::FlowBoxChild::new();
    child.set_widget_name(&game.id);
    child.set_child(Some(&clamp));

    // Keep a handle so a single game can be refreshed without rebuilding the
    // whole grid (which would re-decode every cover).
    let picture_ref = picture_for_handle.clone();
    ui.tiles.borrow_mut().insert(
        game.id.clone(),
        TileHandle {
            child: child.clone(),
            picture: picture_ref,
            name: name.clone(),
            badge: badge.clone(),
            generation: generation.clone(),
            cover_path: RefCell::new(None),
            animated: Cell::new(animated),
        },
    );
    child
}

fn make_row(ui: &Rc<Ui>, game: &Game, dirs: &AppDirs) -> adw::ActionRow {
    let mut badges = vec![game.source.label().to_string()];
    if game.online_fix {
        badges.push("online-fix".to_string());
    }
    let row = adw::ActionRow::builder()
        .title(&game.name)
        .subtitle(badges.join(" · "))
        .activatable(true)
        .build();
    row.set_widget_name(&game.id);

    match cover_path_for(dirs, game, false) {
        Some(path) => {
            let cover = gtk::Picture::builder()
                .file(&gio::File::for_path(&path))
                .content_fit(gtk::ContentFit::Cover)
                .width_request(56)
                .height_request(84)
                .css_classes(["game-cover"])
                .build();
            row.add_prefix(&cover);
        }
        None => {
            let icon = gtk::Image::builder()
                .icon_name("applications-games-symbolic")
                .pixel_size(56)
                .build();
            row.add_prefix(&icon);
        }
    }

    let edit = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text("Edit game")
        .valign(gtk::Align::Center)
        .build();
    let edit_ui = ui.clone();
    let edit_id = game.id.clone();
    edit.connect_clicked(move |_| dialogs::open_editor(edit_ui.clone(), &edit_id));
    row.add_suffix(&edit);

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
    row.add_controller(controller);
    row
}

/// Finds a stored cover matching the requested display type, falling back to
/// the other type so a game always shows something.
fn cover_path_for(dirs: &AppDirs, game: &Game, animated: bool) -> Option<PathBuf> {
    let prefix = format!("{}-", util::slugify(&game.id));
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
        animated_cover.or(static_cover)
    } else {
        static_cover.or(animated_cover)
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
