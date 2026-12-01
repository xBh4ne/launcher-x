// SPDX-License-Identifier: GPL-3.0-or-later

//! Main window, game grid and background job handling.

use gio::prelude::*;
use gtk::prelude::*;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use adw::prelude::*;

use launcherx_core::APP_NAME;
use launcherx_core::covers;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::import;
use launcherx_core::launch::{self, LaunchPlan};
use launcherx_core::library::Library;
use launcherx_core::model::{Game, LaunchMode, Source, meta};
use launcherx_core::paths::AppDirs;
use launcherx_core::proton::{self, ProtonInstallation};
use launcherx_core::settings::{self, CoverType, Settings, ViewMode};
use launcherx_core::util::{self, ProcessRoot};
use launcherx_core::winetricks;

use crate::animated;
use crate::artwork_fetch::ArtworkFetcher;
use crate::bigpicture::{self, BigPicture};
use crate::cover_index::{CoverIndex, cover_path_for};
use crate::cursors;
use crate::dialogs;
use crate::game_session;
use crate::jobs::{self, CoverPhase, CoverProgress, CoverSummary, CoverTarget, Job};
use crate::thumbs;
use crate::widgets::{cover_dims, icon_name, list_thumb_dims, make_row, make_tile, source_icon};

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
}

pub(crate) struct TileHandle {
    pub(crate) child: gtk::FlowBoxChild,
    pub(crate) picture: gtk::Picture,
    pub(crate) name: gtk::Label,
    pub(crate) status_overlay: gtk::Overlay,
    pub(crate) status_label: gtk::Label,
    pub(crate) status_spinner: gtk::Spinner,
    pub(crate) status_fade: Rc<RefCell<Option<glib::SourceId>>>,
    pub(crate) generation: Arc<AtomicU64>,
    pub(crate) cover_path: RefCell<Option<PathBuf>>,
    /// The current cover is animated and should play.
    pub(crate) animated: Cell<bool>,
    /// A frame worker currently owns a slot in the animation budget.
    pub(crate) animating: Cell<bool>,
}

/// A persistent list row. Rows are created once and only filtered, sorted and
/// updated in place, so searching never destroys covers or restarts workers.
pub(crate) struct ListRowHandle {
    pub(crate) row: gtk::ListBoxRow,
    pub(crate) picture: gtk::Picture,
    pub(crate) stack: gtk::Stack,
    pub(crate) title: gtk::Label,
    pub(crate) subtitle: gtk::Label,
    pub(crate) store_icon: gtk::Image,
    pub(crate) generation: Arc<AtomicU64>,
    pub(crate) cover_path: RefCell<Option<PathBuf>>,
    pub(crate) animated: Cell<bool>,
    pub(crate) animating: Cell<bool>,
}

/// A live animated preview inside the cover picker.
pub struct PickerPreview {
    pub picture: gtk::Picture,
    pub generation: Arc<AtomicU64>,
}

/// Sort key and visibility of one game, computed once per rebuild.
struct ViewEntry {
    visible: bool,
    last_played: i64,
    added: i64,
    name: String,
}

impl ViewEntry {
    fn order(&self, other: &Self) -> std::cmp::Ordering {
        other
            .last_played
            .cmp(&self.last_played)
            .then_with(|| other.added.cmp(&self.added))
            .then_with(|| self.name.cmp(&other.name))
    }
}

#[derive(Debug)]
struct PendingCover {
    target: CoverTarget,
    path: PathBuf,
    animated: bool,
}

#[derive(Debug)]
struct AnimTask {
    key: String,
    path: PathBuf,
    generation: Arc<AtomicU64>,
    my_generation: u64,
    width: i32,
    height: i32,
    fps: u32,
    token: u64,
}

#[derive(Default)]
struct AnimScheduler {
    queue: VecDeque<AnimTask>,
    /// Workers still decoding/caching their frames, with their tile key.
    starting: HashMap<u64, String>,
    /// Workers playing already decoded frames (unbounded: everything visible
    /// plays).
    playing: HashMap<u64, String>,
    /// When a playing cover left the prefetch area. Offscreen playback is
    /// stopped only after a grace period, so scrolling back and forth never
    /// pauses and restarts covers the user is looking at.
    away_since: HashMap<String, Instant>,
}

/// Maximum number of covers being decoded at the same time. Playback has no
/// limit, so every visible cover animates; decoding is staged to avoid a burst
/// of dozens of heavy decoders after the window appears.
const MAX_ANIMATION_PREPARES: usize = 8;
/// An offscreen animation keeps running for this long before being stopped.
const OFFSCREEN_GRACE: Duration = Duration::from_secs(2);
/// Covers handed to GTK per main loop tick; keeps scrolling responsive during
/// startup with large libraries.
const COVERS_PER_TICK: usize = 4;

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
    /// Swaps the desktop view and the Big Picture presentation layer in the
    /// same window, so both share every backend and every process.
    pub app_stack: gtk::Stack,
    pub overlay: adw::ToastOverlay,
    pub flow: gtk::FlowBox,
    pub list: gtk::ListBox,
    pub view_stack: gtk::Stack,
    pub view_group: adw::ToggleGroup,
    pub grid_scroller: gtk::ScrolledWindow,
    pub list_scroller: gtk::ScrolledWindow,
    pub stack: gtk::Stack,
    pub status: adw::StatusPage,
    /// Shown only when the library has no local games: opens the folder picker
    /// from the empty state instead of the toolbar.
    pub empty_add: gtk::Button,
    pub search: gtk::SearchEntry,
    pub sidebar_toggle: gtk::ToggleButton,
    pub sidebar_revealer: gtk::Revealer,
    pub filter_label: gtk::Label,
    pub category_list: gtk::ListBox,
    pub scan_button: gtk::Button,
    pub big_picture_button: gtk::Button,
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
    /// Automatic cover searches stay quiet: they must not steal the progress
    /// panel or show a summary while the user is just adding games.
    cover_quiet: Cell<bool>,
    /// Scans that arrive while another update runs are replayed afterwards.
    pending_auto_covers: RefCell<Vec<Game>>,
    cover_cancel: RefCell<Arc<AtomicBool>>,
    /// Single asset worker, shared with Big Picture so newly imported games
    /// get heroes/logos/icons even before the console view is opened.
    pub(crate) artwork_fetcher: ArtworkFetcher,
    exe_prompt_queue: RefCell<Vec<String>>,
    exe_prompt_open: Cell<bool>,
    pub editor_cover_rows:
        RefCell<std::collections::HashMap<String, glib::WeakRef<adw::ActionRow>>>,
    pub picker_previews: RefCell<std::collections::HashMap<String, PickerPreview>>,
    pub tx: jobs::Sender,
    pub(crate) tiles: RefCell<HashMap<String, TileHandle>>,
    pub(crate) list_rows: RefCell<HashMap<String, ListRowHandle>>,
    rx: RefCell<Option<jobs::Receiver>>,
    /// Cancels the job-channel async watch when the UI is dropped.
    job_watch: RefCell<Option<crate::wakeup::Watch>>,
    /// Filter and sort state for the current rebuild.
    view: RefCell<HashMap<String, ViewEntry>>,
    cover_index: RefCell<CoverIndex>,
    pending_covers: RefCell<VecDeque<PendingCover>>,
    animations: RefCell<AnimScheduler>,
    /// Animations start shortly after the window appears, so decoding heavy
    /// covers never competes with the first paint.
    animations_ready: Cell<bool>,
    /// Modal dialogs pause playback so they stay responsive and the GPU is not
    /// busy animating covers nobody can see.
    animations_paused: Cell<u32>,
    pub(crate) anim_cache_dir: PathBuf,
    thumbs: thumbs::ThumbPool,
    /// The Big Picture page is built on first use and then kept for re-entry.
    big_picture: RefCell<Option<Rc<BigPicture>>>,
    /// Bumped whenever the desktop rebuilds its view. Big Picture uses it to
    /// refresh lazily without sharing widget code.
    pub(crate) content_generation: Cell<u64>,
    /// While Big Picture is visible, the hidden desktop is not rebuilt: doing
    /// so would create hundreds of tiles and textures nobody can see.
    pub(crate) defer_desktop: Cell<bool>,
    /// Debounced settings/library writes triggered by the dialogs.
    settings_save: RefCell<Option<glib::SourceId>>,
    library_save: RefCell<Option<glib::SourceId>>,
    /// Launches the user cancelled on purpose, so their failure is not shown as
    /// an error.
    cancelled_sessions: RefCell<HashSet<String>>,
}

pub fn activate(
    application: &adw::Application,
    scan_on_start: bool,
    open_preferences: bool,
    open_picker: Option<String>,
    open_big_picture: bool,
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
    cursors::apply_tree(&search_popover);

    let sidebar_toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text(format!("{} (Ctrl+B)", i18n::tr(lang, "toggle_categories")))
        .active(true)
        .build();
    header.pack_start(&sidebar_toggle);

    // Only the reload action stays in the toolbar; adding folders and
    // refreshing covers live in Preferences.
    let scan_button = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(format!("{} (Ctrl+R)", i18n::tr(lang, "rescan")))
        .build();
    header.pack_start(&scan_button);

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
    header.pack_start(&view_group);

    // Right side, from the window controls leftwards: menu (Preferences),
    // Big Picture, search. The view switch lives with the left actions.
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(i18n::tr(lang, "main_menu"))
        .build();
    header.pack_end(&menu_button);
    let big_picture_button = gtk::Button::builder()
        .icon_name("view-fullscreen-symbolic")
        .tooltip_text(i18n::tr(lang, "enter_big_picture"))
        .build();
    header.pack_end(&big_picture_button);
    header.pack_end(&search_button);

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
    cursors::apply_tree(&popover);

    let category_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    let epic_icon = icon_name("EpicGamesLauncher", "applications-games-symbolic");
    let online_icon = "web-browser-symbolic".to_string();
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

    let empty_add = gtk::Button::builder()
        .label(i18n::tr(lang, "add_folder"))
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    let empty_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Center)
        .build();
    empty_box.append(&empty_add);
    let status = adw::StatusPage::builder()
        .title(i18n::tr(lang, "no_games"))
        .description(i18n::tr(lang, "no_games_desc"))
        .icon_name("input-gaming-symbolic")
        .build();
    status.set_child(Some(&empty_box));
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
    // Same simple fade as every Big Picture screen change.
    let app_stack = gtk::Stack::builder()
        .hexpand(true)
        .vexpand(true)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(240)
        .build();
    app_stack.add_named(&overlay, Some("desktop"));
    window.set_content(Some(&app_stack));

    install_css();
    let cover_index = CoverIndex::scan(&dirs.covers_dir());
    let thumbs = thumbs::ThumbPool::start(dirs.cover_thumbs_dir(), tx.clone());
    let anim_cache_dir = dirs.animation_cache_dir();
    let artwork_fetcher =
        ArtworkFetcher::start(dirs.artwork_index_file(), dirs.artwork_dir(), tx.clone());
    let ui = Rc::new(Ui {
        state: RefCell::new(state),
        window,
        overlay,
        flow,
        list,
        view_stack,
        view_group,
        grid_scroller: scrolled,
        list_scroller: list_scrolled,
        stack,
        status,
        empty_add,
        search,
        sidebar_toggle,
        sidebar_revealer,
        filter_label,
        category_list,
        scan_button,
        big_picture_button,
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
        cover_quiet: Cell::new(false),
        pending_auto_covers: RefCell::new(Vec::new()),
        cover_cancel: RefCell::new(Arc::new(AtomicBool::new(false))),
        artwork_fetcher,
        exe_prompt_queue: RefCell::new(Vec::new()),
        exe_prompt_open: Cell::new(false),
        editor_cover_rows: RefCell::new(std::collections::HashMap::new()),
        picker_previews: RefCell::new(std::collections::HashMap::new()),
        tx,
        tiles: RefCell::new(HashMap::new()),
        list_rows: RefCell::new(HashMap::new()),
        rx: RefCell::new(Some(rx)),
        job_watch: RefCell::new(None),
        view: RefCell::new(HashMap::new()),
        cover_index: RefCell::new(cover_index),
        pending_covers: RefCell::new(VecDeque::new()),
        animations: RefCell::new(AnimScheduler::default()),
        animations_ready: Cell::new(false),
        animations_paused: Cell::new(0),
        anim_cache_dir,
        thumbs,
        big_picture: RefCell::new(None),
        content_generation: Cell::new(0),
        defer_desktop: Cell::new(false),
        app_stack,
        settings_save: RefCell::new(None),
        library_save: RefCell::new(None),
        cancelled_sessions: RefCell::new(HashSet::new()),
    });

    cursors::apply_on_map(&ui.window);
    ui.connect_signals();
    ui.setup_monitors();
    for warning in warnings {
        ui.toast(&warning);
    }
    // When the app starts directly in Big Picture, the desktop tiles are not
    // built until the user leaves it. This keeps startup and memory focused on
    // the visible interface; the desktop is rebuilt on exit.
    let start_in_bp = open_big_picture || ui.state.borrow().settings.big_picture_auto_start;
    ui.defer_desktop.set(start_in_bp);
    if !start_in_bp {
        ui.rebuild();
    }
    ui.window.present();
    if start_in_bp {
        bigpicture::enter(&ui);
    }
    ui.sync_desktop_entries();
    {
        let cache = ui.anim_cache_dir.clone();
        let (width, height) = cover_dims(&ui);
        let scale = ui.thumb_scale();
        std::thread::spawn(move || {
            animated::prune_animation_cache(&cache, Some((width * scale, height * scale)));
        });
    }
    let ui_animations = ui.clone();
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        ui_animations.animations_ready.set(true);
        ui_animations.retune_animations();
    });
    // Warm the decoded animation cache in the background for covers that are
    // not on screen yet. Playback stays limited to what is visible; only the
    // expensive decode is done ahead of time so scrolling starts immediately.
    let ui_warm = ui.clone();
    glib::timeout_add_local_once(Duration::from_secs(3), move || {
        if ui_warm.big_picture().is_some_and(|bp| bp.is_active()) {
            // The Big Picture cards use static thumbnails; do not spend CPU
            // decoding animated covers for the hidden desktop.
            return;
        }
        let (paths, width, height) = {
            let state = ui_warm.state.borrow();
            if state.settings.cover_type != CoverType::Animated {
                (Vec::new(), 0, 0)
            } else {
                let index = ui_warm.cover_index.borrow();
                let mut paths = Vec::new();
                for game in state.library.games() {
                    if let Some(path) = cover_path_for(&index, game, true)
                        && animated::is_animated_path(&path)
                    {
                        paths.push(path);
                    }
                }
                // One canonical frame size for both views: the grid size.
                // List rows scale these frames down, so switching views never
                // needs a second decode of the same loop.
                let (width, height) = cover_dims(&ui_warm);
                let scale = ui_warm.thumb_scale();
                (paths, width * scale, height * scale)
            }
        };
        if !paths.is_empty() {
            let cache = ui_warm.anim_cache_dir.clone();
            std::thread::Builder::new()
                .name("launcherx-anim-warm".into())
                .spawn(move || animated::warm_cache(cache, paths, width, height))
                .ok();
        }
    });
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
        // The first layout is ready: drop animations that are not on screen.
        ui_pending.retune_animations();
    });
    if open_preferences {
        // Let the main window appear first: the dialog is built after the
        // first frame instead of delaying startup.
        let ui_preferences = ui.clone();
        glib::timeout_add_local_once(Duration::from_millis(50), move || {
            dialogs::open_settings(ui_preferences.clone());
        });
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
            deferred.start_scan();
        }
    });

    // Jobs wake the main loop through their self-pipe: an idle launcher no
    // longer wakes up every 16 ms just to poll an empty channel. If the pipe
    // could not be created, keep the old polling timer as a safe fallback.
    let weak = Rc::downgrade(&ui);
    let watch = ui.rx.borrow().as_ref().and_then(|receiver| {
        receiver.watch(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if let Some(receiver) = ui.rx.borrow().as_ref() {
                receiver.clear_wakeup();
            }
            ui.poll_jobs();
        })
    });
    if watch.is_none() {
        // No self-pipe (out of file descriptors): keep polling.
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_local(Duration::from_millis(16), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            ui.poll_jobs();
            glib::ControlFlow::Continue
        });
    }
    *ui.job_watch.borrow_mut() = watch;
}

impl Ui {
    pub fn toast(&self, message: &str) {
        if let Some(bp) = self.big_picture()
            && bp.is_active()
        {
            bp.toast(message);
            return;
        }
        self.overlay.add_toast(adw::Toast::new(message));
    }

    pub fn lang(&self) -> Lang {
        i18n::resolve(self.state.borrow().settings.language.as_deref())
    }

    /// The Big Picture page, if it was opened at least once.
    pub(crate) fn big_picture(&self) -> Option<Rc<BigPicture>> {
        self.big_picture.borrow().clone()
    }

    pub(crate) fn set_big_picture(&self, big_picture: Rc<BigPicture>) {
        *self.big_picture.borrow_mut() = Some(big_picture);
    }

    /// Enters the controller-first interface.
    pub fn enter_big_picture(self: &Rc<Self>) {
        bigpicture::enter(self);
    }

    /// Shows or hides the category sidebar (Ctrl+B on the desktop).
    pub(crate) fn toggle_sidebar(&self) {
        self.sidebar_toggle
            .set_active(!self.sidebar_toggle.is_active());
    }

    /// Real lifecycle state shared by both presentation layers.
    pub fn game_status(&self, id: &str) -> GameStatus {
        self.state
            .borrow()
            .running
            .get(id)
            .map(|tracked| tracked.status)
            .unwrap_or(GameStatus::Idle)
    }

    /// True while any game process is still tracked by the launcher.
    pub fn has_running_game(&self) -> bool {
        !self.state.borrow().running.is_empty()
    }

    pub(crate) fn cover_path_for_game(&self, game: &Game, animated: bool) -> Option<PathBuf> {
        cover_path_for(&self.cover_index.borrow(), game, animated)
    }

    pub(crate) fn request_cover_thumb(
        &self,
        target: CoverTarget,
        generation: u64,
        source: &std::path::Path,
        width: u32,
        height: u32,
    ) {
        self.thumbs
            .request(target, generation, source, width, height);
    }

    /// Physical pixels per logical pixel for cover thumbnails. Read lazily so
    /// a window created before realization still gets crisp covers on HiDPI.
    pub(crate) fn thumb_scale(&self) -> i32 {
        self.window.scale_factor().max(1)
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
                "-",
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
                "-",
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
            progress.current_game.as_deref().unwrap_or("-")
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
        {
            // Tiles are recreated at a new size: the old animation frames are
            // useless and would otherwise keep the useful cache from fitting.
            let cache = self.anim_cache_dir.clone();
            let (width, height) = cover_dims(self);
            let scale = self.thumb_scale();
            std::thread::spawn(move || {
                animated::prune_animation_cache(&cache, Some((width * scale, height * scale)));
            });
        }
        for (_, tile) in self.tiles.borrow_mut().drain() {
            tile.generation.fetch_add(1, Ordering::SeqCst);
            self.flow.remove(&tile.child);
        }
        for (_, row) in self.list_rows.borrow_mut().drain() {
            row.generation.fetch_add(1, Ordering::SeqCst);
            self.list.remove(&row.row);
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
            // `current_exe` points inside the temporary AppImage mount, which
            // disappears when the launcher exits. The `APPIMAGE` variable is
            // the real file path, so generated entries keep working.
            let exe = std::env::var_os("APPIMAGE")
                .map(std::path::PathBuf::from)
                .or_else(|| std::env::current_exe().ok())
                .unwrap_or_else(|| std::path::PathBuf::from("rogue-launcher"));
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
        // Filter and sort are installed once. They read the view snapshot built
        // by `rebuild`, so typing in the search field never performs a library
        // lookup or allocates a lowercase string per child.
        let weak = Rc::downgrade(self);
        self.flow.set_filter_func(move |child| {
            weak.upgrade()
                .is_some_and(|ui| ui.entry_visible(child.widget_name().as_str()))
        });
        let weak = Rc::downgrade(self);
        self.flow.set_sort_func(move |a, b| match weak.upgrade() {
            Some(ui) => ui.entry_order(a.widget_name().as_str(), b.widget_name().as_str()),
            None => gtk::Ordering::Equal,
        });
        let weak = Rc::downgrade(self);
        self.list.set_filter_func(move |row| {
            weak.upgrade()
                .is_some_and(|ui| ui.entry_visible(row.widget_name().as_str()))
        });
        let weak = Rc::downgrade(self);
        self.list.set_sort_func(move |a, b| match weak.upgrade() {
            Some(ui) => ui.entry_order(a.widget_name().as_str(), b.widget_name().as_str()),
            None => gtk::Ordering::Equal,
        });

        let ui = self.clone();
        self.search.connect_search_changed(move |entry| {
            ui.state.borrow_mut().search = entry.text().to_string();
            ui.rebuild();
        });

        // Scrolling changes which animated covers are visible. Throttle
        // instead of debounce: retune runs every 60 ms while scrolling, so
        // covers entering the viewport start immediately instead of waiting
        // for the user to stop.
        let retune_debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let schedule_retune = {
            let ui = self.clone();
            let debounce = retune_debounce.clone();
            Rc::new(move || {
                if debounce.borrow().is_some() {
                    return;
                }
                let ui = ui.clone();
                let debounce_inner = debounce.clone();
                let id = glib::timeout_add_local_once(Duration::from_millis(60), move || {
                    debounce_inner.borrow_mut().take();
                    ui.retune_animations();
                });
                *debounce.borrow_mut() = Some(id);
            })
        };
        for scroller in [&self.grid_scroller, &self.list_scroller] {
            let schedule = schedule_retune.clone();
            scroller
                .vadjustment()
                .connect_value_changed(move |_| schedule());
            let schedule = schedule_retune.clone();
            scroller.connect_map(move |_| schedule());
            let schedule = schedule_retune.clone();
            scroller.connect_notify_local(Some("height"), move |_, _| schedule());
        }

        let ui = self.clone();
        self.empty_add
            .connect_clicked(move |_| ui.add_library_folder());
        let ui = self.clone();
        self.scan_button.connect_clicked(move |_| ui.start_scan());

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
            ui.rebuild();
        });

        let ui = self.clone();
        self.preferences_button.connect_clicked(move |_| {
            ui.menu_popover.set_visible(false);
            dialogs::open_settings(ui.clone());
        });
        let ui = self.clone();
        self.big_picture_button.connect_clicked(move |_| {
            ui.enter_big_picture();
        });
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ui = self.clone();
        key.connect_key_pressed(move |_, key, _, modifiers| {
            let control = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            if control && key == gtk::gdk::Key::b {
                // Inside Big Picture Ctrl+B still leaves it; on the desktop it
                // toggles the category sidebar.
                if ui.big_picture().is_some_and(|bp| bp.is_active()) {
                    bigpicture::toggle(&ui);
                } else {
                    ui.toggle_sidebar();
                }
                return glib::Propagation::Stop;
            }
            if control
                && key == gtk::gdk::Key::r
                && !ui.big_picture().is_some_and(|bp| bp.is_active())
            {
                ui.start_scan();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(key);
        let window = self.window.clone();
        self.about_button
            .connect_clicked(move |_| show_about(&window));
        let application = self.window.application();
        let ui_quit = self.clone();
        self.quit_button.connect_clicked(move |_| {
            ui_quit.save_settings_now();
            ui_quit.save_library_now();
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
        self.content_generation
            .set(self.content_generation.get() + 1);
        if self.defer_desktop.get() {
            // Big Picture is on screen. Rebuild its visible page directly
            // instead of polling the generation from a timer; building the
            // hidden desktop now would waste CPU and memory. It is rebuilt
            // once when the user leaves Big Picture.
            if let Some(bp) = self.big_picture() {
                bp.content_changed();
            }
            return;
        }
        let mode = self.state.borrow().settings.view_mode;
        // Build only the widgets of the visible view. The other view is created
        // lazily when the user switches to it, which keeps startup cheap.
        if mode == ViewMode::Grid {
            self.sync_tiles();
        }
        self.rebuild_view();
        if mode == ViewMode::List {
            self.sync_list_rows();
        }

        // Filtering and sorting happen on the existing widgets: switching
        // category or searching never destroys a tile or re-decodes a cover.
        self.flow.invalidate_filter();
        self.flow.invalidate_sort();
        self.list.invalidate_filter();
        self.list.invalidate_sort();

        let count = self
            .view
            .borrow()
            .values()
            .filter(|entry| entry.visible)
            .count();
        let lang = self.lang();
        if count == 0 {
            let (searching, filter, has_local, library_empty) = {
                let state = self.state.borrow();
                (
                    !state.search.trim().is_empty(),
                    state.filter,
                    state
                        .library
                        .games()
                        .iter()
                        .any(|game| game.source == Source::Local && !game.hidden),
                    state.library.games().iter().all(|game| game.hidden),
                )
            };
            // First run (or no local games on the All/Local sections): offer
            // the folder picker here instead of keeping it in the toolbar.
            // Once a local game is imported this page disappears.
            let folders = !has_local && !searching && matches!(filter, Filter::All | Filter::Local);
            if folders {
                self.status.set_title(i18n::tr(lang, "no_local_games"));
                self.status
                    .set_description(Some(i18n::tr(lang, "no_local_games_desc")));
            } else if library_empty {
                self.status.set_title(i18n::tr(lang, "no_games"));
                self.status
                    .set_description(Some(i18n::tr(lang, "no_games_desc")));
            } else {
                self.status.set_title(i18n::tr(lang, "no_matches"));
                self.status.set_description(None);
            }
            self.empty_add.set_visible(folders);
        }
        self.stack
            .set_visible_child_name(if count == 0 { "empty" } else { "games" });
        self.view_stack.set_visible_child_name(mode.name());
        self.queue_cover_loads();
        self.retune_animations();
    }

    /// Snapshots visibility and sort keys once per rebuild. The GTK filter and
    /// sort callbacks then only do hash lookups instead of scanning the library
    /// and allocating lowercase names for every comparison.
    fn rebuild_view(&self) {
        let mut view = HashMap::new();
        {
            let state = self.state.borrow();
            let needle = state.search.trim().to_lowercase();
            view.reserve(state.library.games().len());
            for game in state.library.games() {
                if game.hidden {
                    continue;
                }
                let source_ok = match state.filter {
                    Filter::All => true,
                    Filter::Steam => game.source == Source::Steam,
                    Filter::Epic => game.source == Source::Epic,
                    Filter::Local => game.source == Source::Local,
                    Filter::Fixed => game.online_fix,
                };
                let name = game.name.to_lowercase();
                let visible = source_ok && (needle.is_empty() || name.contains(&needle));
                view.insert(
                    game.id.clone(),
                    ViewEntry {
                        visible,
                        last_played: game.last_played,
                        added: game.added,
                        name,
                    },
                );
            }
        }
        *self.view.borrow_mut() = view;
    }

    fn entry_visible(&self, id: &str) -> bool {
        self.view
            .borrow()
            .get(id)
            .is_some_and(|entry| entry.visible)
    }

    fn entry_order(&self, a: &str, b: &str) -> gtk::Ordering {
        let view = self.view.borrow();
        match (view.get(a), view.get(b)) {
            (Some(a), Some(b)) => match a.order(b) {
                std::cmp::Ordering::Less => gtk::Ordering::Smaller,
                std::cmp::Ordering::Greater => gtk::Ordering::Larger,
                std::cmp::Ordering::Equal => gtk::Ordering::Equal,
            },
            (Some(_), None) => gtk::Ordering::Smaller,
            (None, Some(_)) => gtk::Ordering::Larger,
            (None, None) => gtk::Ordering::Equal,
        }
    }

    /// Adds/removes tiles only when the library actually changes.
    fn sync_tiles(self: &Rc<Self>) {
        let stale: Vec<String> = {
            let state = self.state.borrow();
            let ids: HashSet<&str> = state
                .library
                .games()
                .iter()
                .filter(|game| !game.hidden)
                .map(|game| game.id.as_str())
                .collect();
            let tiles = self.tiles.borrow();
            tiles
                .keys()
                .filter(|id| !ids.contains(id.as_str()))
                .cloned()
                .collect()
        };
        for id in stale {
            if let Some(tile) = self.tiles.borrow_mut().remove(&id) {
                // Stop any animation worker still streaming a tile that is gone.
                tile.generation.fetch_add(1, Ordering::SeqCst);
                self.flow.remove(&tile.child);
            }
        }

        let additions: Vec<Game> = {
            let state = self.state.borrow();
            let tiles = self.tiles.borrow();
            state
                .library
                .games()
                .iter()
                .filter(|game| !game.hidden && !tiles.contains_key(&game.id))
                .cloned()
                .collect()
        };
        for game in additions {
            let child = make_tile(self, &game);
            self.flow.append(&child);
        }

        // Keep labels in sync without cloning games or rebuilding widgets.
        let state = self.state.borrow();
        let tiles = self.tiles.borrow();
        for game in state.library.games() {
            if let Some(tile) = tiles.get(&game.id)
                && tile.name.label() != game.name.as_str()
            {
                tile.name.set_label(&game.name);
            }
        }
    }

    /// Creates list rows on first use and afterwards only updates them. Filter
    /// and sort are applied by the list itself, so typing never reloads covers.
    fn sync_list_rows(self: &Rc<Self>) {
        let stale: Vec<String> = {
            let state = self.state.borrow();
            let ids: HashSet<&str> = state
                .library
                .games()
                .iter()
                .filter(|game| !game.hidden)
                .map(|game| game.id.as_str())
                .collect();
            let rows = self.list_rows.borrow();
            rows.keys()
                .filter(|id| !ids.contains(id.as_str()))
                .cloned()
                .collect()
        };
        for id in stale {
            if let Some(handle) = self.list_rows.borrow_mut().remove(&id) {
                handle.generation.fetch_add(1, Ordering::SeqCst);
                self.list.remove(&handle.row);
            }
        }

        let additions: Vec<Game> = {
            let state = self.state.borrow();
            let rows = self.list_rows.borrow();
            state
                .library
                .games()
                .iter()
                .filter(|game| !game.hidden && !rows.contains_key(&game.id))
                .cloned()
                .collect()
        };
        for game in additions {
            let row = make_row(self, &game);
            self.list.append(&row);
        }

        let state = self.state.borrow();
        let rows = self.list_rows.borrow();
        for game in state.library.games() {
            let Some(handle) = rows.get(&game.id) else {
                continue;
            };
            if handle.title.label() != game.name.as_str() {
                handle.title.set_label(&game.name);
            }
            if handle.subtitle.label() != game.source.label() {
                handle.subtitle.set_label(game.source.label());
                handle
                    .store_icon
                    .set_icon_name(Some(source_icon(game.source)));
            }
        }
    }

    /// Queues the cover of one game for a view. The path is resolved through
    /// the cached directory index, so no `read_dir` runs per tile.
    pub(crate) fn enqueue_cover(&self, target: CoverTarget, game: &Game) {
        let animated_setting = self.state.borrow().settings.cover_type == CoverType::Animated;
        let desired = {
            let index = self.cover_index.borrow();
            cover_path_for(&index, game, animated_setting)
        };
        let Some(path) = desired else {
            if let CoverTarget::List(id) = &target
                && let Some(row) = self.list_rows.borrow().get(id)
            {
                row.stack.set_visible_child_name("placeholder");
            }
            return;
        };
        let animated = animated_setting && animated::is_animated_path(&path);
        let mut pending = self.pending_covers.borrow_mut();
        let item = PendingCover {
            target: target.clone(),
            path,
            animated,
        };
        if let Some(existing) = pending.iter_mut().find(|item| item.target == target) {
            *existing = item;
        } else {
            pending.push_back(item);
        }
    }

    /// Hands covers to GTK a few at a time so startup and scrolling stay
    /// responsive even with hundreds of games.
    pub fn queue_cover_loads(self: &Rc<Self>) {
        // Nothing can be seen before the window is mapped, and the scale
        // factor (and therefore the thumbnail size) is only reliable then.
        if !self.window.is_mapped() {
            let ui = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(20), move || ui.queue_cover_loads());
            return;
        }
        let mut batch = Vec::with_capacity(COVERS_PER_TICK);
        {
            let mut pending = self.pending_covers.borrow_mut();
            for _ in 0..COVERS_PER_TICK {
                let Some(item) = pending.pop_front() else {
                    break;
                };
                batch.push(item);
            }
        }
        if batch.is_empty() {
            return;
        }
        let more = !self.pending_covers.borrow().is_empty();
        for item in batch {
            match item.target {
                CoverTarget::Grid(id) => self.load_cover(&id, item.path, item.animated),
                CoverTarget::List(id) => self.load_list_cover(&id, item.path, item.animated),
                CoverTarget::BigPicture(_) => {}
                CoverTarget::Launch(_) => {}
            }
        }
        if more {
            let ui = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(1), move || ui.queue_cover_loads());
        }
    }

    /// Refreshes a single game in place. Saving a game or downloading one
    /// cover must not rebuild and re-decode every cover in the library.
    pub fn update_tile(self: &Rc<Self>, game_id: &str) {
        let (game, animated_setting) = {
            let state = self.state.borrow();
            let Some(game) = state.library.game(game_id).cloned() else {
                return;
            };
            (game, state.settings.cover_type == CoverType::Animated)
        };
        // A rename changes the sort order in both presentation layers. Covers
        // and other metadata only refresh the affected game, so a full cover
        // update never rebuilds the whole Big Picture list.
        let renamed = self
            .tiles
            .borrow()
            .get(game_id)
            .is_some_and(|tile| tile.name.label() != game.name.as_str())
            || self
                .list_rows
                .borrow()
                .get(game_id)
                .is_some_and(|row| row.title.label() != game.name.as_str());
        if renamed {
            self.content_generation
                .set(self.content_generation.get() + 1);
        }
        // Big Picture uses the same library: refresh the one affected card and
        // its backdrop, never the whole interface.
        bigpicture::cover_changed(self, game_id);
        if let Some(tile) = self.tiles.borrow().get(game_id) {
            tile.name.set_label(&game.name);
        }
        if let Some(row) = self.list_rows.borrow().get(game_id) {
            if row.title.label() != game.name.as_str() {
                row.title.set_label(&game.name);
            }
            if row.subtitle.label() != game.source.label() {
                row.subtitle.set_label(game.source.label());
                row.store_icon.set_icon_name(Some(source_icon(game.source)));
            }
        }
        if !self.tiles.borrow().contains_key(game_id)
            && !self.list_rows.borrow().contains_key(game_id)
        {
            return;
        }

        let desired = {
            let index = self.cover_index.borrow();
            cover_path_for(&index, &game, animated_setting)
        };
        let animated = animated_setting
            && desired
                .as_ref()
                .is_some_and(|path| animated::is_animated_path(path));
        match desired {
            Some(path) => {
                self.load_cover(game_id, path.clone(), animated);
                self.load_list_cover(game_id, path, animated);
            }
            None => {
                self.clear_cover(game_id);
                self.clear_list_cover(game_id);
            }
        }
    }

    /// Forces a cover to reload even when the file path is unchanged.
    /// Cover files are named by game id and kind, so picking a different cover
    /// of the same kind overwrites the same path.
    pub fn reload_cover_tile(self: &Rc<Self>, game_id: &str) {
        if let Some(tile) = self.tiles.borrow().get(game_id) {
            *tile.cover_path.borrow_mut() = None;
            tile.animated.set(false);
            tile.animating.set(false);
            tile.generation.fetch_add(1, Ordering::SeqCst);
            tile.picture.set_file(None::<&gio::File>);
            tile.picture.set_paintable(None::<&gtk::gdk::Texture>);
        }
        if let Some(row) = self.list_rows.borrow().get(game_id) {
            *row.cover_path.borrow_mut() = None;
            row.animated.set(false);
            row.animating.set(false);
            row.generation.fetch_add(1, Ordering::SeqCst);
            row.picture.set_file(None::<&gio::File>);
            row.picture.set_paintable(None::<&gtk::gdk::Texture>);
            row.stack.set_visible_child_name("loading");
        }
        self.update_tile(game_id);
    }

    /// Reloads every cover in place, e.g. after switching between static and
    /// animated artwork. Tiles and rows are kept, so only the images change.
    pub fn reload_all_covers(self: &Rc<Self>) {
        let ids: Vec<String> = {
            let tiles = self.tiles.borrow();
            let rows = self.list_rows.borrow();
            tiles
                .keys()
                .chain(rows.keys())
                .cloned()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect()
        };
        for id in ids {
            self.reload_cover_tile(&id);
        }
    }

    /// Loads (or reloads) the cover of one tile: a cached thumbnail is shown
    /// immediately and animated covers additionally queue a frame worker.
    pub fn load_cover(self: &Rc<Self>, game_id: &str, path: PathBuf, animated: bool) {
        let generation = {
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
            tile.animating.set(false);
            animated::invalidate(&tile.generation)
        };
        let Some(generation_arc) = self
            .tiles
            .borrow()
            .get(game_id)
            .map(|tile| tile.generation.clone())
        else {
            return;
        };
        let (width, height) = cover_dims(self);
        let scale = self.thumb_scale();
        self.thumbs.request(
            CoverTarget::Grid(game_id.to_string()),
            generation,
            &path,
            (width * scale) as u32,
            (height * scale) as u32,
        );
        if animated {
            self.queue_animation(AnimTask {
                key: game_id.to_string(),
                path,
                generation: generation_arc,
                my_generation: generation,
                width,
                height,
                fps: 0,
                token: animated::next_token(),
            });
        }
    }

    /// Same as [`Ui::load_cover`] for the persistent list rows.
    fn load_list_cover(self: &Rc<Self>, game_id: &str, path: PathBuf, animated: bool) {
        let generation = {
            let rows = self.list_rows.borrow();
            let Some(row) = rows.get(game_id) else {
                return;
            };
            let same = {
                let current = row.cover_path.borrow();
                current.as_ref() == Some(&path) && row.animated.get() == animated
            };
            if same {
                return;
            }
            *row.cover_path.borrow_mut() = Some(path.clone());
            row.animated.set(animated);
            row.animating.set(false);
            row.stack.set_visible_child_name("loading");
            animated::invalidate(&row.generation)
        };
        let Some(generation_arc) = self
            .list_rows
            .borrow()
            .get(game_id)
            .map(|row| row.generation.clone())
        else {
            return;
        };
        let (thumb_width, thumb_height) = list_thumb_dims();
        let scale = self.thumb_scale();
        self.thumbs.request(
            CoverTarget::List(game_id.to_string()),
            generation,
            &path,
            (thumb_width * scale) as u32,
            (thumb_height * scale) as u32,
        );
        if animated {
            // Animate at the grid frame size: the list picture scales it down,
            // and both views share the same animation cache and frame rate.
            let (width, height) = cover_dims(self);
            self.queue_animation(AnimTask {
                key: format!("list:{game_id}"),
                path,
                generation: generation_arc,
                my_generation: generation,
                width,
                height,
                fps: 0,
                token: animated::next_token(),
            });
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
        tile.animating.set(false);
        tile.generation.fetch_add(1, Ordering::SeqCst);
        tile.picture.set_file(None::<&gio::File>);
        tile.picture.set_paintable(None::<&gtk::gdk::Texture>);
    }

    fn clear_list_cover(self: &Rc<Self>, game_id: &str) {
        let rows = self.list_rows.borrow();
        let Some(row) = rows.get(game_id) else {
            return;
        };
        if row.cover_path.borrow().is_none() {
            return;
        }
        *row.cover_path.borrow_mut() = None;
        row.animated.set(false);
        row.animating.set(false);
        row.generation.fetch_add(1, Ordering::SeqCst);
        row.picture.set_file(None::<&gio::File>);
        row.picture.set_paintable(None::<&gtk::gdk::Texture>);
        row.stack.set_visible_child_name("placeholder");
    }

    /// Adds an animation to the queue, replacing a pending entry for the same
    /// tile, then starts as many workers as the budget allows.
    fn queue_animation(self: &Rc<Self>, task: AnimTask) {
        {
            let mut scheduler = self.animations.borrow_mut();
            if let Some(existing) = scheduler.queue.iter_mut().find(|item| item.key == task.key) {
                *existing = task;
            } else {
                scheduler.queue.push_back(task);
            }
        }
        self.pump_animations();
    }

    fn pump_animations(self: &Rc<Self>) {
        if !self.animations_ready.get() || self.animations_paused.get() > 0 {
            return;
        }
        loop {
            let task = {
                let mut scheduler = self.animations.borrow_mut();
                if scheduler.starting.len() >= MAX_ANIMATION_PREPARES {
                    return;
                }
                // Only start covers the user can actually see. Playback has no
                // limit: every visible cover animates. `starting` only bounds
                // how many are decoded at once.
                let index = scheduler.queue.iter().position(|task| {
                    self.animation_target_current(&task.key, task.my_generation)
                        && self.target_visible(&task.key)
                        // Never spawn a second worker for a cover that is
                        // already preparing or playing: duplicate frame
                        // streams cause flicker and double the CPU.
                        && !scheduler.starting.values().any(|key| key == &task.key)
                        && !scheduler.playing.values().any(|key| key == &task.key)
                });
                let Some(index) = index else {
                    return;
                };
                let task = scheduler.queue.remove(index).expect("checked index");
                scheduler.starting.insert(task.token, task.key.clone());
                task
            };
            tracing::debug!("animation preparing for {}", task.key);
            self.set_target_animating(&task.key, true);
            animated::spawn_with_fps_limit(
                task.key,
                task.path,
                task.generation,
                task.my_generation,
                self.tx.clone(),
                task.width,
                task.height,
                task.fps,
                task.token,
                self.anim_cache_dir.clone(),
            );
        }
    }

    /// Stops every animation (starting or playing) and forgets the queue.
    fn stop_all_animations(self: &Rc<Self>) {
        let keys: Vec<String> = {
            let scheduler = self.animations.borrow();
            scheduler
                .starting
                .values()
                .chain(scheduler.playing.values())
                .cloned()
                .collect()
        };
        for key in keys {
            self.stop_animation_target(&key);
            self.set_target_animating(&key, false);
            self.restore_static(&key);
        }
        let mut scheduler = self.animations.borrow_mut();
        scheduler.starting.clear();
        scheduler.playing.clear();
        scheduler.queue.clear();
        scheduler.away_since.clear();
    }

    fn stop_animation_target(&self, key: &str) {
        if let Some(id) = key.strip_prefix("list:") {
            if let Some(row) = self.list_rows.borrow().get(id) {
                animated::invalidate(&row.generation);
            }
        } else if let Some(tile) = self.tiles.borrow().get(key) {
            animated::invalidate(&tile.generation);
        }
    }

    /// Pauses all cover animations while a modal dialog is open. Nested
    /// dialogs use a counter.
    pub fn pause_animations(self: &Rc<Self>) {
        let paused = self.animations_paused.get();
        self.animations_paused.set(paused + 1);
        if paused == 0 {
            self.stop_all_animations();
        }
    }

    /// Resumes the animation of every visible animated cover.
    pub fn resume_animations(self: &Rc<Self>) {
        let paused = self.animations_paused.get();
        self.animations_paused.set(paused.saturating_sub(1));
        if paused > 1 {
            return;
        }
        self.requeue_visible_animations();
        self.retune_animations();
    }

    fn requeue_visible_animations(self: &Rc<Self>) {
        let keys: Vec<String> = {
            let tiles = self.tiles.borrow();
            let rows = self.list_rows.borrow();
            tiles
                .iter()
                .filter(|(_, tile)| tile.animated.get())
                .map(|(id, _)| id.clone())
                .chain(
                    rows.iter()
                        .filter(|(_, row)| row.animated.get())
                        .map(|(id, _)| format!("list:{id}")),
                )
                .collect()
        };
        for key in keys {
            self.requeue_animation(&key);
        }
    }

    /// Debounced settings write used by dialogs (sliders and text fields can
    /// fire dozens of changes per second).
    pub fn schedule_save_settings(self: &Rc<Self>) {
        if let Some(id) = self.settings_save.borrow_mut().take() {
            id.remove();
        }
        let ui = self.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(300), move || {
            ui.settings_save.borrow_mut().take();
            ui.save_settings_now();
        });
        *self.settings_save.borrow_mut() = Some(id);
    }

    pub fn save_settings_now(&self) {
        let state = self.state.borrow();
        if let Err(error) = settings::save_settings(&state.dirs.settings_file(), &state.settings) {
            tracing::error!("could not save settings: {error}");
        }
    }

    /// Debounced library write used by the game editor.
    pub fn schedule_save_library(self: &Rc<Self>) {
        if let Some(id) = self.library_save.borrow_mut().take() {
            id.remove();
        }
        let ui = self.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(300), move || {
            ui.library_save.borrow_mut().take();
            ui.save_library_now();
        });
        *self.library_save.borrow_mut() = Some(id);
    }

    pub fn save_library_now(&self) {
        let state = self.state.borrow();
        if let Err(error) = state.library.save() {
            tracing::error!("could not save library: {error}");
        }
    }

    /// True when the tile or row is inside the visible viewport and actually
    /// mapped. Filtered out games and the hidden view do not animate.
    fn target_visible(&self, key: &str) -> bool {
        self.target_visibility(key, false)
    }

    /// Like [`Ui::target_visible`] but treats an unavailable allocation as
    /// "keep running". Used to decide whether a playing animation may stop.
    fn target_should_keep(&self, key: &str) -> bool {
        self.target_visibility(key, true)
    }

    fn target_visibility(&self, key: &str, keep_on_unknown: bool) -> bool {
        let (list_key, game_id) = match key.strip_prefix("list:") {
            Some(id) => (true, id),
            None => (false, key),
        };
        let mode = self.state.borrow().settings.view_mode;
        if list_key != (mode == ViewMode::List) {
            return false;
        }
        // Filtered-out or hidden games must not animate even if their widget
        // still has a stale allocation.
        if !self.entry_visible(game_id) {
            return false;
        }
        // Measure against the scroll *content* (FlowBox/ListBox), never the
        // scroller: bounds relative to the scroller are viewport based for the
        // list, which made every row look off-screen after scrolling.
        let (widget, content, scroller) = if list_key {
            let rows = self.list_rows.borrow();
            let Some(row) = rows.get(game_id) else {
                return false;
            };
            (
                row.row.clone().upcast::<gtk::Widget>(),
                self.list.clone().upcast::<gtk::Widget>(),
                &self.list_scroller,
            )
        } else {
            let tiles = self.tiles.borrow();
            let Some(tile) = tiles.get(key) else {
                return false;
            };
            (
                tile.child.clone().upcast::<gtk::Widget>(),
                self.flow.clone().upcast::<gtk::Widget>(),
                &self.grid_scroller,
            )
        };
        if !widget.is_mapped() {
            return false;
        }
        let Some(bounds) = widget.compute_bounds(&content) else {
            // During a scroll the allocation can be briefly unavailable. Do
            // not stop a running animation because of that; just do not start
            // a new one.
            return keep_on_unknown;
        };
        let adjustment = scroller.vadjustment();
        let top = adjustment.value();
        let visible_height = scroller.height().max(1) as f64;
        let bottom = top + visible_height;
        // One full viewport of prefetch: small scrolls never stop animations
        // the user can still see, and covers entering the viewport are ready.
        let margin = visible_height;
        let y0 = bounds.y() as f64 - margin;
        let y1 = bounds.y() as f64 + bounds.height() as f64 + margin;
        y1 > top && y0 < bottom
    }

    /// Stops animations that scrolled out of view and starts the queued ones
    /// that are visible now. Debounced by the scroll handler.
    fn retune_animations(self: &Rc<Self>) {
        let running: Vec<String> = {
            let scheduler = self.animations.borrow();
            scheduler
                .starting
                .values()
                .chain(scheduler.playing.values())
                .cloned()
                .collect()
        };
        let now = Instant::now();
        let mut to_stop = Vec::new();
        {
            let mut scheduler = self.animations.borrow_mut();
            for key in &running {
                if self.target_should_keep(key) {
                    scheduler.away_since.remove(key);
                } else {
                    scheduler.away_since.entry(key.clone()).or_insert(now);
                }
            }
            // Forget entries whose worker already ended.
            scheduler
                .away_since
                .retain(|key, _| running.iter().any(|running| running == key));
            for (key, since) in &scheduler.away_since {
                if now.duration_since(*since) >= OFFSCREEN_GRACE {
                    to_stop.push(key.clone());
                }
            }
        }
        for key in to_stop {
            self.animations.borrow_mut().away_since.remove(&key);
            self.stop_animation_target(&key);
            self.set_target_animating(&key, false);
            self.restore_static(&key);
            // Queue it again so it resumes as soon as it is visible.
            self.requeue_animation(&key);
        }
        self.pump_animations();
    }

    /// Rebuilds the animation task of one existing target from its current
    /// cover. Used when a tile scrolled back into view.
    fn requeue_animation(self: &Rc<Self>, key: &str) {
        if let Some(id) = key.strip_prefix("list:") {
            let (width, height) = cover_dims(self);
            let task = {
                let rows = self.list_rows.borrow();
                rows.get(id).and_then(|row| {
                    let path = row.cover_path.borrow().clone()?;
                    Some(AnimTask {
                        key: key.to_string(),
                        path,
                        generation: row.generation.clone(),
                        my_generation: row.generation.load(Ordering::SeqCst),
                        width,
                        height,
                        fps: 0,
                        token: animated::next_token(),
                    })
                })
            };
            if let Some(task) = task {
                self.queue_animation(task);
            }
        } else {
            let (width, height) = cover_dims(self);
            let task = {
                let tiles = self.tiles.borrow();
                tiles.get(key).and_then(|tile| {
                    let path = tile.cover_path.borrow().clone()?;
                    Some(AnimTask {
                        key: key.to_string(),
                        path,
                        generation: tile.generation.clone(),
                        my_generation: tile.generation.load(Ordering::SeqCst),
                        width,
                        height,
                        fps: 0,
                        token: animated::next_token(),
                    })
                })
            };
            if let Some(task) = task {
                self.queue_animation(task);
            }
        }
    }

    fn animation_target_current(&self, key: &str, generation: u64) -> bool {
        if let Some(id) = key.strip_prefix("list:") {
            self.list_rows
                .borrow()
                .get(id)
                .is_some_and(|row| row.generation.load(Ordering::SeqCst) == generation)
        } else {
            self.tiles
                .borrow()
                .get(key)
                .is_some_and(|tile| tile.generation.load(Ordering::SeqCst) == generation)
        }
    }

    fn set_target_animating(&self, key: &str, running: bool) {
        if let Some(id) = key.strip_prefix("list:") {
            if let Some(row) = self.list_rows.borrow().get(id) {
                row.animating.set(running);
            }
        } else if let Some(tile) = self.tiles.borrow().get(key) {
            tile.animating.set(running);
        }
    }

    /// Restores the cached thumbnail of a tile whose frame worker exited.
    fn restore_static(self: &Rc<Self>, key: &str) {
        if let Some(id) = key.strip_prefix("list:") {
            let info = {
                let rows = self.list_rows.borrow();
                rows.get(id).and_then(|row| {
                    let path = row.cover_path.borrow().clone()?;
                    Some((path, row.generation.load(Ordering::SeqCst)))
                })
            };
            let Some((path, generation)) = info else {
                return;
            };
            let (width, height) = list_thumb_dims();
            let scale = self.thumb_scale();
            self.thumbs.request(
                CoverTarget::List(id.to_string()),
                generation,
                &path,
                (width * scale) as u32,
                (height * scale) as u32,
            );
        } else {
            let info = {
                let tiles = self.tiles.borrow();
                tiles.get(key).and_then(|tile| {
                    let path = tile.cover_path.borrow().clone()?;
                    Some((path, tile.generation.load(Ordering::SeqCst)))
                })
            };
            let Some((path, generation)) = info else {
                return;
            };
            let (width, height) = cover_dims(self);
            let scale = self.thumb_scale();
            self.thumbs.request(
                CoverTarget::Grid(key.to_string()),
                generation,
                &path,
                (width * scale) as u32,
                (height * scale) as u32,
            );
        }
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

    pub fn setup_monitors(self: &Rc<Self>) {
        let mut paths = Vec::new();
        {
            let state = self.state.borrow();
            for root in &state.settings.local_library_dirs {
                if !root.is_dir() {
                    continue;
                }
                paths.push(root.clone());
                // A game folder is often copied in stages: watch its children
                // too, so the executable arriving later still triggers a scan.
                if let Ok(entries) = std::fs::read_dir(root) {
                    for entry in entries.flatten() {
                        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                            paths.push(entry.path());
                        }
                    }
                }
            }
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
        paths.sort();
        paths.dedup();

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
                    ui.start_scan();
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
        {
            let mut queue = self.exe_prompt_queue.borrow_mut();
            for id in ids {
                if !queue.contains(&id) {
                    queue.push(id);
                }
            }
        }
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

    pub fn start_scan(&self) {
        let settings = self.state.borrow().settings.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            tracing::info!("scanning Steam, Epic and local libraries");
            let report = import::scan_all(&settings);
            let _ = tx.send(Job::Scanned(report));
        });
    }

    pub fn start_cover_download(self: &Rc<Self>, games: Vec<Game>, force: bool, quiet: bool) {
        if self.cover_running.get() {
            if quiet {
                // A manual update is already using the worker. Replay these
                // games as soon as it finishes instead of showing a toast.
                self.pending_auto_covers.borrow_mut().extend(games);
            } else {
                self.toast(i18n::tr(self.lang(), "cover_update_running"));
            }
            return;
        }
        let (dirs, configs, fallback, grid) = {
            let state = self.state.borrow();
            (
                state.dirs.clone(),
                state.settings.providers.clone(),
                state.settings.cover_fallback,
                state.settings.cover_type.grid_type(),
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
            if !quiet {
                self.toast(i18n::tr(self.lang(), "cover_update_nothing"));
            }
            return;
        }
        let providers_ready = configs
            .iter()
            .any(|config| config.enabled && config.has_credentials());
        if !providers_ready && games.iter().all(|game| game.cover_url.is_none()) {
            if !quiet {
                self.toast(i18n::tr(self.lang(), "cover_no_providers"));
            }
            return;
        }

        let total = games.len();
        self.cover_quiet.set(quiet);
        self.cover_running.set(true);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cover_cancel.replace(cancel.clone());
        if !quiet {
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
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            run_cover_update(games, dirs, configs, fallback, grid, cancel, tx);
        });
    }

    /// Called after a scan merges freshly discovered games. Both the cover
    /// providers and the Big Picture asset worker are filled in the background
    /// with the user's current settings; no dialog is disturbed.
    fn auto_fetch_new_games(self: &Rc<Self>, games: Vec<Game>) {
        if games.is_empty() {
            return;
        }
        tracing::info!(
            "fetching covers and Big Picture assets for {} new game(s)",
            games.len()
        );
        if let Some(key) = self.state.borrow().settings.sgdb_key() {
            self.artwork_fetcher.request_batch(games.clone(), &key);
        }
        self.start_cover_download(games, false, true);
    }

    pub fn launch_game(&self, game_id: &str) {
        let state = self.state.borrow();
        let Some(game) = state.library.game(game_id).cloned() else {
            return;
        };
        let busy = state.running.get(game_id).is_some_and(|tracked| {
            matches!(
                tracked.status,
                GameStatus::Launching | GameStatus::Running | GameStatus::Stopping
            )
        });
        if busy {
            return;
        }
        let settings = state.settings.clone();
        let dirs = state.dirs.clone();
        drop(state);

        tracing::info!("launch requested: {} ({})", game.name, game.id);
        // A previous cancelled launch may never have reported its terminal
        // event (for example when the game ignored SIGTERM); do not let that
        // stale flag suppress a real failure now.
        self.cancelled_sessions.borrow_mut().remove(game_id);
        {
            let mut state = self.state.borrow_mut();
            state.running.insert(
                game_id.to_string(),
                TrackedGame {
                    status: GameStatus::Launching,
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
            if settings.install_winetricks
                && game.source == Source::Local
                && game.launch_mode == LaunchMode::Umu
                && game.is_windows()
            {
                let verbs = winetricks::effective_verbs(&game, &settings);
                let pending = winetricks::pending_verbs(&game, &settings, &dirs, &verbs, false);
                if !pending.is_empty() {
                    let lang = i18n::resolve(settings.language.as_deref());
                    if winetricks::find().is_none() {
                        let _ = tx.send(Job::LaunchStatus {
                            game_id: id.clone(),
                            message: match lang {
                                Lang::It => format!(
                                    "winetricks non trovato: componenti Windows non installati per {name}"
                                ),
                                Lang::En => format!(
                                    "winetricks not found: Windows components not installed for {name}"
                                ),
                            },
                        });
                    } else {
                        let _ = tx.send(Job::LaunchStatus {
                            game_id: id.clone(),
                            message: match lang {
                                Lang::It => {
                                    format!("Installazione dei componenti Windows per {name}...")
                                }
                                Lang::En => {
                                    format!("Installing Windows components for {name}...")
                                }
                            },
                        });
                        let report = winetricks::install(&game, &settings, &dirs, &pending, false);
                        if let Some(error) = &report.error {
                            tracing::warn!("winetricks for {name}: {error}");
                            let _ = tx.send(Job::LaunchStatus {
                                game_id: id.clone(),
                                message: match lang {
                                    Lang::It => {
                                        format!("Componenti Windows per {name}: {error}")
                                    }
                                    Lang::En => {
                                        format!("Windows components for {name}: {error}")
                                    }
                                },
                            });
                        } else if report.ran {
                            let _ = tx.send(Job::LaunchStatus {
                                game_id: id.clone(),
                                message: match lang {
                                    Lang::It => {
                                        format!("Componenti Windows pronti per {name}")
                                    }
                                    Lang::En => {
                                        format!("Windows components ready for {name}")
                                    }
                                },
                            });
                        }
                        let _ = tx.send(Job::LaunchStatus {
                            game_id: id.clone(),
                            message: format!("{} {name}…", i18n::tr(lang, "bp_launching_game")),
                        });
                    }
                }
            }
            let mode = game.launch_mode;
            let root = game
                .meta_path(meta::STEAM_INSTALL_DIR)
                .or_else(|| game.location())
                .map(|path| ProcessRoot::new(&path));
            let marker = match mode {
                LaunchMode::Steam => game
                    .app_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .map(|id| format!("AppId={id}")),
                _ => game
                    .executable
                    .as_ref()
                    .map(|path| path.display().to_string()),
            };
            let store_launch = matches!(mode, LaunchMode::Steam | LaunchMode::Epic);
            let direct = mode == LaunchMode::Native;
            let result =
                LaunchPlan::build(&game, &settings, &dirs).and_then(|plan| plan.spawn(&dirs));
            let (error, pid) = match result {
                Ok((pid, child)) => {
                    tracing::info!("started {name} (pid {pid})");
                    game_session::start(
                        game_session::Session {
                            game_id: id.clone(),
                            root,
                            marker,
                            store_launch,
                            direct,
                        },
                        child,
                        tx.clone(),
                    );
                    (None, Some(pid))
                }
                Err(error) => {
                    let message = error.to_string();
                    tracing::error!("could not start {name}: {message}");
                    (Some(message), None)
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
        {
            let mut rx = self.rx.borrow_mut();
            let Some(receiver) = rx.as_mut() else {
                return;
            };
            // Animation frames and cover jobs must not be starved: handle a
            // bounded batch per wakeup so the main loop reaches a frame, then
            // continue from a short timeout if more jobs are already queued.
            let mut budget = 32;
            while budget > 0 {
                match receiver.try_recv() {
                    Ok(job) => {
                        self.handle_job(job);
                        budget -= 1;
                    }
                    Err(_) => return,
                }
            }
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(1), move || {
            if let Some(ui) = weak.upgrade() {
                ui.poll_jobs();
            }
        });
    }

    fn handle_job(self: &Rc<Self>, job: Job) {
        match job {
            Job::Scanned(report) => {
                let mut state = self.state.borrow_mut();
                let before: HashSet<String> = state
                    .library
                    .games()
                    .iter()
                    .map(|game| game.id.clone())
                    .collect();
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
                let added = games_added_by(&before, state.library.games().iter());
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
                // New games must not wait for a manual "Update covers": fetch
                // their art and Big Picture assets on the existing workers,
                // then watch their folders in case files arrive in stages.
                self.setup_monitors();
                self.auto_fetch_new_games(added);
            }
            Job::Message(message) => self.toast(&message),
            Job::LaunchStatus { game_id, message } => {
                if let Some(bp) = self.big_picture()
                    && bp.is_active()
                {
                    bp.launch_status(&game_id, &message);
                } else {
                    self.toast(&message);
                }
            }
            Job::CoverFrame(frame) => {
                if let Some(preview) = self.picker_previews.borrow().get(&frame.game_id) {
                    if preview.generation.load(Ordering::SeqCst) == frame.generation
                        && let Some(texture) = animated::texture_for(frame)
                    {
                        preview.picture.set_paintable(Some(&texture));
                    }
                    return;
                }
                if let Some(id) = frame.game_id.strip_prefix("list:") {
                    let rows = self.list_rows.borrow();
                    if let Some(row) = rows.get(id)
                        && row.generation.load(Ordering::SeqCst) == frame.generation
                        && let Some(texture) = animated::texture_for(frame)
                    {
                        row.picture.set_paintable(Some(&texture));
                        row.stack.set_visible_child_name("image");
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
            Job::CoverThumb {
                target,
                generation,
                path,
            } => self.apply_thumbnail(target, generation, path),
            Job::AnimationReady { token } => {
                let key = {
                    let mut scheduler = self.animations.borrow_mut();
                    let key = scheduler.starting.remove(&token);
                    if let Some(key) = &key {
                        scheduler.playing.insert(token, key.clone());
                    }
                    key
                };
                if let Some(key) = key {
                    tracing::debug!("animation playing for {key}");
                    // A preparation slot is free: start the next visible cover.
                    self.pump_animations();
                }
            }
            Job::AnimationEnded { token } => {
                let key = {
                    let mut scheduler = self.animations.borrow_mut();
                    scheduler
                        .starting
                        .remove(&token)
                        .or_else(|| scheduler.playing.remove(&token))
                };
                if let Some(key) = key {
                    let still_running = {
                        let scheduler = self.animations.borrow();
                        scheduler.starting.values().any(|running| running == &key)
                            || scheduler.playing.values().any(|running| running == &key)
                    };
                    if !still_running {
                        self.set_target_animating(&key, false);
                        self.restore_static(&key);
                    }
                    self.pump_animations();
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
                if let Some(path) = path {
                    self.cover_index.borrow_mut().insert(&path);
                    if let Some(game) = state.library.game_mut(&game_id) {
                        game.cover = Some(path);
                        updated = true;
                    }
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
            Job::Backdrop {
                game_id,
                generation,
                path,
            } => {
                if let Some(bp) = self.big_picture() {
                    bp.apply_backdrop(&game_id, generation, path);
                }
            }
            Job::HomeBlur {
                game_id,
                generation,
                path,
            } => {
                if let Some(bp) = self.big_picture() {
                    bp.apply_home_blur(&game_id, generation, path);
                }
            }
            Job::CoverColors {
                game_id,
                generation,
                colors,
                palette,
            } => {
                if let Some(bp) = self.big_picture() {
                    bp.apply_cover_colors(&game_id, generation, colors, palette);
                }
            }
            Job::Artwork {
                game_id,
                paths,
                error,
            } => {
                if let Some(bp) = self.big_picture() {
                    bp.apply_artwork(&game_id, paths, error);
                }
            }
            Job::CoverProgress(progress) => {
                if !self.cover_quiet.get() {
                    self.update_cover_progress(&progress);
                }
            }
            Job::CoverSummary(summary) => {
                let quiet = self.cover_quiet.replace(false);
                self.cover_running.set(false);
                self.cover_cancel_button.set_sensitive(true);
                // Always collapse the progress panel: a quiet run must never
                // leave a stale "searching" bar from an earlier update.
                self.cover_progress.set_reveal_child(false);
                if !quiet {
                    self.show_cover_summary(&summary);
                }
                let pending = std::mem::take(&mut *self.pending_auto_covers.borrow_mut());
                if !pending.is_empty() {
                    self.auto_fetch_new_games(pending);
                }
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
                    if let Some(bp) = self.big_picture()
                        && bp.is_active()
                    {
                        bp.launch_failed(&game_id);
                    }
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
                let message = match self.lang() {
                    Lang::It => format!("Avvio di {name}"),
                    Lang::En => format!("Launching {name}"),
                };
                if let Some(bp) = self.big_picture()
                    && bp.is_active()
                {
                    bp.launch_spawned(&game_id, pid);
                } else {
                    self.toast(&message);
                }
                self.rebuild();
            }
            Job::GameSession(event) => self.handle_session_event(event),
        }
    }

    fn handle_session_event(self: &Rc<Self>, event: game_session::SessionEvent) {
        match event {
            game_session::SessionEvent::Running { game_id } => {
                if let Some(tracked) = self.state.borrow_mut().running.get_mut(&game_id) {
                    tracked.status = GameStatus::Running;
                }
                self.set_tile_status(&game_id, GameStatus::Running);
                if let Some(bp) = self.big_picture() {
                    bp.session_running(&game_id);
                }
            }
            game_session::SessionEvent::Stopping { game_id } => {
                if let Some(tracked) = self.state.borrow_mut().running.get_mut(&game_id) {
                    tracked.status = GameStatus::Stopping;
                }
                self.set_tile_status(&game_id, GameStatus::Stopping);
            }
            game_session::SessionEvent::Exited { game_id, code } => {
                tracing::info!("game session ended: {game_id} (code {code:?})");
                let cancelled = self.cancelled_sessions.borrow_mut().remove(&game_id);
                self.state.borrow_mut().running.remove(&game_id);
                self.set_tile_status(&game_id, GameStatus::Idle);
                if cancelled {
                    self.toast(i18n::tr(self.lang(), "bp_launch_cancelled"));
                }
                if let Some(bp) = self.big_picture() {
                    bp.session_exited(&game_id);
                }
            }
            game_session::SessionEvent::Failed { game_id, reason } => {
                let cancelled = self.cancelled_sessions.borrow_mut().remove(&game_id);
                if cancelled {
                    self.state.borrow_mut().running.remove(&game_id);
                    self.set_tile_status(&game_id, GameStatus::Idle);
                    self.toast(i18n::tr(self.lang(), "bp_launch_cancelled"));
                } else {
                    if let Some(tracked) = self.state.borrow_mut().running.get_mut(&game_id) {
                        tracked.status = GameStatus::Error;
                    }
                    self.set_tile_status(&game_id, GameStatus::Error);
                    let key = match reason {
                        game_session::SessionFailure::EarlyExit => "bp_launch_early_exit",
                        game_session::SessionFailure::Timeout => "bp_launch_timeout",
                    };
                    self.toast(i18n::tr(self.lang(), key));
                }
                if let Some(bp) = self.big_picture() {
                    bp.session_failed(&game_id);
                }
            }
        }
    }

    /// Marks a launch as intentionally cancelled so the session monitor's
    /// failure event does not show an error toast.
    pub(crate) fn cancel_game_session(&self, game_id: &str) {
        self.cancelled_sessions
            .borrow_mut()
            .insert(game_id.to_string());
    }

    /// Applies a generated thumbnail to the view that requested it, unless the
    /// tile changed or an animation already took over.
    fn apply_thumbnail(
        self: &Rc<Self>,
        target: CoverTarget,
        generation: u64,
        path: Option<PathBuf>,
    ) {
        match target {
            CoverTarget::Grid(id) => {
                let tiles = self.tiles.borrow();
                let Some(tile) = tiles.get(&id) else {
                    return;
                };
                if tile.generation.load(Ordering::SeqCst) != generation || tile.animating.get() {
                    return;
                }
                let source = tile.cover_path.borrow().clone();
                let Some(path) = path.or(source) else {
                    return;
                };
                tracing::debug!("thumbnail ready for grid tile {id}");
                tile.picture.set_paintable(None::<&gtk::gdk::Texture>);
                tile.picture.set_file(Some(&gio::File::for_path(&path)));
            }
            CoverTarget::List(id) => {
                let rows = self.list_rows.borrow();
                let Some(row) = rows.get(&id) else {
                    return;
                };
                if row.generation.load(Ordering::SeqCst) != generation || row.animating.get() {
                    return;
                }
                let source = row.cover_path.borrow().clone();
                let Some(path) = path.or(source) else {
                    row.stack.set_visible_child_name("placeholder");
                    return;
                };
                tracing::debug!("thumbnail ready for list row {id}");
                row.picture.set_paintable(None::<&gtk::gdk::Texture>);
                row.picture.set_file(Some(&gio::File::for_path(&path)));
            }
            CoverTarget::BigPicture(id) => {
                if let Some(bp) = self.big_picture() {
                    bigpicture::apply_thumbnail(&bp, &id, generation, path);
                }
            }
            CoverTarget::Launch(id) => {
                if let Some(bp) = self.big_picture() {
                    bp.apply_launch_thumbnail(&id, generation, path.as_deref());
                }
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
        self.start_cover_download(games, true, false);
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
        cursors::apply_on_map(&dialog);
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
            ui.start_cover_download(games, true, false);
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
                        ui.start_scan();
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

/// Games present after a scan that were not in the library before it.
/// Used to fetch covers and Big Picture assets only for genuinely new games.
fn games_added_by<'a>(
    before: &HashSet<String>,
    games: impl Iterator<Item = &'a Game>,
) -> Vec<Game> {
    games
        .filter(|game| !before.contains(&game.id))
        .cloned()
        .collect()
}

fn run_cover_update(
    games: Vec<Game>,
    dirs: AppDirs,
    configs: Vec<launcherx_core::providers::ProviderConfig>,
    fallback: bool,
    grid: launcherx_core::sgdb::GridType,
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
    // Keep the source metadata in memory for the whole run: opening and
    // rewriting the whole JSON file for every game made a large refresh
    // needlessly slow. The file is only reloaded when the manual picker wrote
    // to it, so a user selection made during the run still wins.
    let sources_path = cover_sources::sources_file(&dirs);
    let mut sources = cover_sources::CoverSources::open(&sources_path);

    for game in games {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        // The user may have picked a manual cover while a previous game was
        // being processed. Never overwrite it.
        sources.reload_if_changed();
        if sources.is_manual(&game.id) {
            tally.done += 1;
            emit_cover_progress(&tx, &tally, Some(&game.name), None, CoverPhase::Searching);
            continue;
        }
        let mut active_provider: Option<String> = None;
        emit_cover_progress(&tx, &tally, Some(&game.name), None, CoverPhase::Searching);
        let search_game = providers::cover_search_game(&game);
        let result = providers::fetch_with_fallback_for_grid(
            &search_game,
            &configs,
            fallback,
            &cancel,
            grid,
            |event| {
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
            },
        );

        // Stop before starting another download: cancellation must not launch
        // new work just because the previous request had already completed.
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }

        let mut got_cover = false;
        if let Some(candidate) = result.candidate.as_ref() {
            sources.reload_if_changed();
            if sources.is_manual(&game.id) {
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
                        sources.record_found(
                            &game.id,
                            candidate.provider,
                            &candidate.url,
                            &path,
                            &candidate.resource_id,
                        );
                        let _ = sources.save();
                        let _ = tx.send(Job::Cover {
                            game_id: game.id.clone(),
                            path: Some(path),
                            error: None,
                        });
                    }
                    Err(error) => {
                        tally.errors += 1;
                        sources.record_missing(&game.id, CoverOutcome::Error);
                        let _ = sources.save();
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
                    sources.record_missing(&game.id, CoverOutcome::Error);
                    let _ = sources.save();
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
            sources.record_missing(&game.id, CoverOutcome::Error);
            let _ = sources.save();
        } else if result.has_errors() {
            // Do not turn a failed request into a quiet "not found".
            tally.errors += 1;
            sources.record_missing(&game.id, CoverOutcome::Error);
            let _ = sources.save();
        } else {
            tally.not_found += 1;
            sources.record_missing(&game.id, CoverOutcome::NotFound);
            let _ = sources.save();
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

        // Stay polite with public APIs without ever blocking the GTK main loop.
        // The exposed providers allow several requests per second; 350 ms per
        // game made long updates needlessly slow.
        if tally.done < total && !cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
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
        .version(launcherx_core::display_version())
        .developer_name("xBh4ne")
        .comments("A minimal Linux launcher for Steam, Epic and DRM-free games.")
        .website("https://github.com/xBh4ne/rogue-launcher")
        .license_type(gtk::License::Gpl30)
        .build();
    dialog.add_credit_section(
        Some("Credits"),
        &["onlinefix-linux by ZzEdovec", "Cartridges by kramo"],
    );
    cursors::apply_on_map(&dialog);
    dialog.present(Some(window));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_only_returns_games_that_were_not_known_before() {
        let old = Game::new("old", "Old", Source::Local, LaunchMode::Umu);
        let fresh = Game::new("fresh", "Fresh", Source::Local, LaunchMode::Umu);
        let before: HashSet<String> = [old.id.clone()].into_iter().collect();
        let after = [old, fresh];
        let added = games_added_by(&before, after.iter());
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].id, "fresh");
    }
}
