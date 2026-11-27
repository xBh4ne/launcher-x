// SPDX-License-Identifier: GPL-3.0-or-later

//! Immersive, controller-first Big Picture interface.
//!
//! This module is a presentation layer over the existing `Ui` state: it uses
//! the same library, settings, cover cache, launching code and process tracker
//! as the desktop window. No data is duplicated and no second launcher exists.
//!
//! Layout and navigation are deliberately explicit instead of relying on
//! GTK's directional focus: a grid of FlowBox/ListBox rows made the focus jump
//! unpredictably on large libraries. Carousels track (row, column) and the
//! library is a virtualized grid that only materialises cards around the
//! viewport, which keeps memory flat with thousands of games.

mod browser;
mod cards;
mod detail;
mod home;
mod launch;
mod layers;
mod logo;
mod ring;
mod settings_page;
mod status;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;

use launcherx_core::artwork::{ArtworkCache, ArtworkPaths};
use launcherx_core::i18n::{self, Lang};

use crate::app::{GameStatus, Ui};
use crate::artwork_fetch::ArtworkFetcher;
use crate::backdrop;
use crate::gamepad::{self, Button, Direction, Event as PadEvent};
use launcherx_core::model::LaunchMode;

use browser::{Browser, BrowserMode};
use detail::Detail;
use home::Home;
use launch::LaunchOverlay;
use layers::{Crossfade, OpacityFade};
use settings_page::SettingsPage;

/// Top-level screens. `Detail`, `Search` and `Settings` remember where they
/// were opened from, so B always returns to the previous context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Screen {
    Home,
    Library,
    Search,
    Settings,
    Detail,
}

impl Screen {
    fn stack_name(self) -> &'static str {
        match self {
            Screen::Home => "bp-home",
            Screen::Library | Screen::Search => "bp-browser",
            Screen::Settings => "bp-settings",
            Screen::Detail => "bp-detail",
        }
    }

    fn browser_mode(self) -> Option<BrowserMode> {
        match self {
            Screen::Library => Some(BrowserMode::Library),
            Screen::Search => Some(BrowserMode::Search),
            _ => None,
        }
    }
}

/// Artwork dissolve durations: long enough to read as a blend, short enough to
/// feel immediate while browsing quickly with the D-pad.
const BACKGROUND_FADE_MS: u32 = 900;
const HERO_FADE_MS: u32 = 850;
const HOME_FADE_MS: u32 = 700;

/// Card geometry for the current screen. Recomputed when the window changes
/// size so cards stay readable on 720p televisions and 4K monitors alike.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BpSize {
    pub grid_w: i32,
    pub grid_h: i32,
    pub home_w: i32,
    pub icon_size: i32,
    pub logo_max: i32,
    pub logo_height: i32,
    pub margin: i32,
    pub tier: u8,
}

impl BpSize {
    fn compute(window_width: i32, cover_scale: f64) -> Self {
        let width = if window_width > 0 { window_width } else { 1920 };
        let scale = (width as f64 / 1920.0).clamp(0.85, 2.0) * cover_scale.clamp(0.7, 1.5);
        let grid_w = (198.0 * scale).round() as i32;
        let grid_h = (grid_w as f64 * 1.5).round() as i32;
        let home_scale = scale.min(2.0);
        let home_w = (225.0 * home_scale).round() as i32;
        let icon_size = (112.0 * home_scale).round() as i32;
        let logo_max = (600.0 * home_scale).round().clamp(420.0, 1000.0) as i32;
        let logo_height = (200.0 * home_scale).round().clamp(150.0, 380.0) as i32;
        let margin = ((width as f64 * 0.04).round() as i32).clamp(28, 104);
        let tier = if width >= 2600 {
            3
        } else if width >= 1700 {
            2
        } else {
            1
        };
        Self {
            grid_w,
            grid_h,
            home_w,
            icon_size,
            logo_max,
            logo_height,
            margin,
            tier,
        }
    }
}

struct TopBar {
    root: gtk::Box,
    home: gtk::ToggleButton,
    library: gtk::ToggleButton,
    search: gtk::ToggleButton,
    settings: gtk::ToggleButton,
    clock: gtk::Label,
    exit: gtk::Button,
}

pub(crate) struct BigPicture {
    pub(crate) ui: Rc<Ui>,
    /// Page placed in the window stack. Wrapping the interface in a toast
    /// overlay lets notifications stay visible in both presentation modes.
    pub(crate) page: adw::ToastOverlay,
    pub(crate) root: gtk::Overlay,
    content: gtk::Box,
    stack: gtk::Stack,
    topbar: TopBar,

    /// Background composition, bottom to top: night gradient, blurred cover,
    /// dimming gradient, sharp hero and its scrim. Both artwork layers dissolve
    /// between games and never expose a half-decoded texture.
    bg_base: gtk::Box,
    /// Two flat gradients sampled from the selected cover, alternated so a
    /// change of game blends instead of flashing. Used by Library and Search.
    bg_colors: [gtk::Box; 2],
    colors_fades: [OpacityFade; 2],
    colors_active: Cell<usize>,
    colors_generation: Cell<u64>,
    colors_game: RefCell<Option<String>>,
    palette_pool: backdrop::PalettePool,
    color_providers: [gtk::CssProvider; 2],
    bg_cover: Rc<Crossfade>,
    bg_dim: gtk::Box,
    bg_hero: Rc<Crossfade>,
    bg_hero_scrim: gtk::Box,
    hero_scrim_fade: OpacityFade,
    /// Frosted sheet over the left half of the Home/Detail hero. It uses a
    /// blurred copy of the same hero so the title logo and Play pill get a calm,
    /// PS5-like ground without a second, unrelated image.
    home_blur_panel: gtk::Overlay,
    home_blur: Rc<Crossfade>,
    home_panel_fade: OpacityFade,
    home_scrim: gtk::Box,
    home_scrim_fade: OpacityFade,
    home_blur_generation: Cell<u64>,
    home_blur_game: RefCell<Option<String>>,
    home_blur_pool: backdrop::HomeBlurPool,
    hero_game: RefCell<Option<String>>,
    bg_generation: Cell<u64>,
    bg_game: RefCell<Option<String>>,
    backdrop_pool: backdrop::BackdropPool,
    artwork_fetcher: ArtworkFetcher,
    artwork: RefCell<HashMap<String, ArtworkPaths>>,
    artwork_requested: RefCell<HashSet<String>>,

    pub(crate) home: Home,
    pub(crate) browser: Browser,
    pub(crate) detail: Detail,
    pub(crate) settings: SettingsPage,

    launch_overlay: LaunchOverlay,
    session_game: RefCell<Option<String>>,
    session_running: Cell<bool>,
    session_hidden: Cell<bool>,
    session_store: Cell<bool>,
    session_pid: Cell<Option<u32>>,
    session_started: Cell<Option<Instant>>,
    session_tick: RefCell<Option<glib::SourceId>>,
    session_token: Cell<u64>,

    pub(crate) active: Cell<bool>,
    pub(crate) screen: Cell<Screen>,
    previous: Cell<Screen>,
    size: Cell<BpSize>,
    lang: Cell<Lang>,
    seen_generation: Cell<u64>,
    /// While a screen is being remapped, GTK may focus its first card before
    /// `focus_selected` restores the real selection. Focus-driven selection
    /// changes are ignored for this short window.
    restoring: Cell<bool>,
    restore_token: Cell<u64>,

    gamepads: gamepad::Gamepads,
    controllers: RefCell<Vec<String>>,
    held: RefCell<Vec<Direction>>,
    repeat: RefCell<HashMap<Direction, Instant>>,
    tick: RefCell<Option<glib::SourceId>>,
    slow_tick: RefCell<Option<glib::SourceId>>,
    last_width: Cell<i32>,
    was_fullscreen: Cell<bool>,
    color_scheme_before: Cell<adw::ColorScheme>,
}

/// Shows the Big Picture interface in the existing window.
pub(crate) fn enter(ui: &Rc<Ui>) {
    let bp = match ui.big_picture() {
        Some(bp) => bp,
        None => {
            let bp = BigPicture::new(ui.clone());
            ui.app_stack.add_named(&bp.page, Some("bp"));
            ui.set_big_picture(bp.clone());
            bp
        }
    };
    if bp.active.get() {
        return;
    }
    bp.activate();
}

pub(crate) fn toggle(ui: &Rc<Ui>) {
    if let Some(bp) = ui.big_picture()
        && bp.active.get()
    {
        bp.deactivate();
    } else {
        enter(ui);
    }
}

/// Called when the cover of exactly one game changed.
pub(crate) fn cover_changed(ui: &Rc<Ui>, game_id: &str) {
    if let Some(bp) = ui.big_picture() {
        bp.refresh_game(game_id);
    }
}

pub(crate) fn apply_thumbnail(
    bp: &Rc<BigPicture>,
    game_id: &str,
    generation: u64,
    path: Option<PathBuf>,
    color: Option<u32>,
) {
    bp.home
        .apply_thumbnail(game_id, generation, path.as_deref(), color);
    bp.browser
        .apply_thumbnail(game_id, generation, path.as_deref(), color);
}

impl BigPicture {
    fn new(ui: Rc<Ui>) -> Rc<Self> {
        let width = ui.window.width();
        let size = BpSize::compute(width, ui.state.borrow().settings.big_picture_cover_scale);
        let lang = ui.lang();

        let bg_base = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["bp-backdrop-base"])
            .build();
        let bg_colors = [
            gtk::Box::builder()
                .hexpand(true)
                .vexpand(true)
                .opacity(0.0)
                .css_classes(["bp-cover-colors", "bp-cover-colors-a"])
                .build(),
            gtk::Box::builder()
                .hexpand(true)
                .vexpand(true)
                .opacity(0.0)
                .css_classes(["bp-cover-colors", "bp-cover-colors-b"])
                .build(),
        ];
        let bg_cover = Crossfade::new("bp-backdrop");
        let bg_dim = gtk::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .css_classes(["bp-dim"])
            .build();
        let bg_hero = Crossfade::new_fast_out("bp-hero");
        let bg_hero_scrim = gtk::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .opacity(0.0)
            .css_classes(["bp-hero-scrim"])
            .build();
        let home_blur = Crossfade::new("bp-home-blur-picture");
        let home_blur_veil = gtk::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-home-blur-veil"])
            .build();
        let home_blur_panel = gtk::Overlay::builder()
            .hexpand(false)
            .vexpand(true)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Fill)
            .overflow(gtk::Overflow::Hidden)
            .opacity(0.0)
            .css_classes(["bp-home-blur"])
            .child(&home_blur.area)
            .build();
        home_blur_panel.add_overlay(&home_blur_veil);
        let home_scrim = gtk::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .valign(gtk::Align::Fill)
            .opacity(0.0)
            .css_classes(["bp-home-scrim"])
            .build();
        let background = gtk::Grid::builder().hexpand(true).vexpand(true).build();
        background.attach(&bg_base, 0, 0, 1, 1);
        for layer in &bg_colors {
            background.attach(layer, 0, 0, 1, 1);
        }
        background.attach(&bg_cover.area, 0, 0, 1, 1);
        background.attach(&bg_dim, 0, 0, 1, 1);
        background.attach(&bg_hero.area, 0, 0, 1, 1);
        background.attach(&bg_hero_scrim, 0, 0, 1, 1);

        let topbar = build_topbar(lang);

        let home = Home::new(lang);
        let browser = Browser::new(lang);
        let detail = Detail::new(lang);
        let settings = SettingsPage::new(lang);
        let launch_overlay = LaunchOverlay::new(lang);

        let stack = gtk::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(380)
            .build();
        stack.add_named(&home.page, Some("bp-home"));
        stack.add_named(&browser.page, Some("bp-browser"));
        stack.add_named(&detail.page, Some("bp-detail"));
        stack.add_named(&settings.page, Some("bp-settings"));

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        content.append(&topbar.root);
        content.append(&stack);
        let root = gtk::Overlay::builder().child(&background).build();
        root.add_overlay(&home_blur_panel);
        root.add_overlay(&home_scrim);
        root.add_overlay(&content);
        root.add_overlay(&launch_overlay.root);
        root.add_css_class("bp-root");
        let page = adw::ToastOverlay::new();
        page.set_child(Some(&root));
        install_css();
        apply_tier(&root, size.tier);
        let reduce = ui.state.borrow().settings.big_picture_reduce_motion;
        if reduce {
            root.add_css_class("bp-reduce-motion");
        }
        apply_margins(
            &content,
            &home.page,
            topbar.root.upcast_ref(),
            &[
                browser.page.upcast_ref(),
                detail.page.upcast_ref(),
                settings.page.upcast_ref(),
            ],
            size.margin,
            home::content_padding(ui.window.width()).round() as i32,
        );

        let backdrop_pool = backdrop::BackdropPool::start(
            ui.state.borrow().dirs.backdrop_cache_dir(),
            ui.tx.clone(),
        );
        let home_blur_pool = backdrop::HomeBlurPool::start(
            ui.state.borrow().dirs.backdrop_cache_dir(),
            ui.tx.clone(),
        );
        let artwork_index = ui.state.borrow().dirs.artwork_index_file();
        let artwork_root = ui.state.borrow().dirs.artwork_dir();
        let artwork: HashMap<String, ArtworkPaths> = ArtworkCache::open(&artwork_index)
            .existing()
            .into_iter()
            .collect();
        let artwork_fetcher = ArtworkFetcher::start(artwork_index, artwork_root, ui.tx.clone());
        let hero_scrim_fade = OpacityFade::new(&bg_hero_scrim);
        let home_panel_fade = OpacityFade::new(&home_blur_panel);
        let home_scrim_fade = OpacityFade::new(&home_scrim);
        let colors_fades = [
            OpacityFade::new(&bg_colors[0]),
            OpacityFade::new(&bg_colors[1]),
        ];
        let palette_pool = backdrop::PalettePool::start(ui.tx.clone());
        let color_providers = [gtk::CssProvider::new(), gtk::CssProvider::new()];
        if let Some(display) = gtk::gdk::Display::default() {
            for provider in &color_providers {
                gtk::style_context_add_provider_for_display(
                    &display,
                    provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
                );
            }
        }

        let bp = Rc::new(Self {
            ui: ui.clone(),
            page,
            root,
            content,
            stack,
            topbar,
            bg_base,
            bg_colors,
            colors_fades,
            colors_active: Cell::new(1),
            colors_generation: Cell::new(0),
            colors_game: RefCell::new(None),
            palette_pool,
            color_providers,
            bg_cover,
            bg_dim,
            bg_hero,
            bg_hero_scrim,
            hero_scrim_fade,
            home_blur_panel,
            home_blur,
            home_panel_fade,
            home_scrim,
            home_scrim_fade,
            home_blur_generation: Cell::new(0),
            home_blur_game: RefCell::new(None),
            home_blur_pool,
            hero_game: RefCell::new(None),
            bg_generation: Cell::new(0),
            bg_game: RefCell::new(None),
            backdrop_pool,
            artwork_fetcher,
            artwork: RefCell::new(artwork),
            artwork_requested: RefCell::new(HashSet::new()),
            home,
            browser,
            detail,
            settings,
            launch_overlay,
            session_game: RefCell::new(None),
            session_running: Cell::new(false),
            session_hidden: Cell::new(false),
            session_store: Cell::new(false),
            session_pid: Cell::new(None),
            session_started: Cell::new(None),
            session_tick: RefCell::new(None),
            session_token: Cell::new(0),
            active: Cell::new(false),
            screen: Cell::new(Screen::Home),
            previous: Cell::new(Screen::Home),
            size: Cell::new(size),
            lang: Cell::new(lang),
            seen_generation: Cell::new(ui.content_generation.get()),
            restoring: Cell::new(false),
            restore_token: Cell::new(0),
            gamepads: gamepad::Gamepads::start(),
            controllers: RefCell::new(Vec::new()),
            held: RefCell::new(Vec::new()),
            repeat: RefCell::new(HashMap::new()),
            tick: RefCell::new(None),
            slow_tick: RefCell::new(None),
            last_width: Cell::new(width),
            was_fullscreen: Cell::new(false),
            color_scheme_before: Cell::new(adw::ColorScheme::Default),
        });
        crate::cursors::apply_tree(&bp.root);
        bp.connect();
        bp
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.topbar
            .home
            .connect_clicked(move |_| upgrade(&weak, |bp| bp.show_screen(Screen::Home)));
        let weak = Rc::downgrade(self);
        self.topbar
            .library
            .connect_clicked(move |_| upgrade(&weak, |bp| bp.show_screen(Screen::Library)));
        let weak = Rc::downgrade(self);
        self.topbar
            .search
            .connect_clicked(move |_| upgrade(&weak, |bp| bp.open_search()));
        let weak = Rc::downgrade(self);
        self.topbar
            .settings
            .connect_clicked(move |_| upgrade(&weak, |bp| bp.toggle_settings()));
        let weak = Rc::downgrade(self);
        self.topbar
            .exit
            .connect_clicked(move |_| upgrade(&weak, |bp| bp.deactivate()));

        let weak = Rc::downgrade(self);
        self.launch_overlay
            .cancel_button()
            .connect_clicked(move |_| {
                if let Some(bp) = weak.upgrade() {
                    bp.cancel_launch();
                }
            });

        // Keyboard fallback: arrows, Enter, Escape and shortcuts. Events going
        // to a text field are left alone so typing never navigates.
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        key.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(bp) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !bp.active.get() {
                return glib::Propagation::Proceed;
            }
            if bp.session_hidden.get() {
                return glib::Propagation::Stop;
            }
            if bp.launch_overlay.is_visible() || bp.session_game.borrow().is_some() {
                if key == gtk::gdk::Key::Escape {
                    bp.cancel_launch();
                }
                return glib::Propagation::Stop;
            }
            let editing = bp.text_input_focused();
            let control = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let direction = match key {
                gtk::gdk::Key::Up => Some(Direction::Up),
                gtk::gdk::Key::Down => Some(Direction::Down),
                gtk::gdk::Key::Left => Some(Direction::Left),
                gtk::gdk::Key::Right => Some(Direction::Right),
                _ => None,
            };
            if let Some(direction) = direction {
                if editing {
                    if direction == Direction::Down && bp.screen.get().browser_mode().is_some() {
                        bp.browser.focus_results(&bp);
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                bp.navigate(direction);
                return glib::Propagation::Stop;
            }
            if !editing && let Some(character) = key.to_unicode() {
                let screen = match character {
                    '1' => Some(Screen::Home),
                    '2' => Some(Screen::Library),
                    '3' => Some(Screen::Search),
                    '4' => Some(Screen::Settings),
                    _ => None,
                };
                if let Some(screen) = screen {
                    if screen == Screen::Search {
                        bp.open_search();
                    } else if screen == Screen::Settings {
                        if bp.screen.get() != Screen::Settings {
                            bp.previous.set(bp.screen.get());
                            bp.show_screen(Screen::Settings);
                        }
                    } else {
                        bp.show_screen(screen);
                    }
                    return glib::Propagation::Stop;
                }
            }
            match key {
                gtk::gdk::Key::Escape => {
                    bp.back();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    if editing {
                        glib::Propagation::Proceed
                    } else {
                        // Enter activates the focused button (cards, nav,
                        // sort, detail actions); non-button focus uses the
                        // section-specific action.
                        if let Some(focus) = gtk::prelude::RootExt::focus(&bp.ui.window)
                            && focus.is::<gtk::Button>()
                        {
                            focus.activate();
                        } else {
                            bp.confirm();
                        }
                        glib::Propagation::Stop
                    }
                }
                gtk::gdk::Key::f | gtk::gdk::Key::F if control => {
                    bp.open_search();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.root.add_controller(key);

        self.home.connect(self);
        self.browser.connect(self);
        self.detail.connect(self);
        self.settings.connect(self);
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    pub(crate) fn toast(&self, message: &str) {
        self.page.add_toast(adw::Toast::new(message));
    }

    pub(crate) fn launch_game(self: &Rc<Self>, game_id: &str) {
        let Some(game) = self.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        if matches!(
            self.ui.game_status(game_id),
            GameStatus::Launching | GameStatus::Running | GameStatus::Stopping
        ) {
            return;
        }
        let cover = self.ui.cover_path_for_game(&game, false);
        let logo = self.asset_paths(game_id).logo;
        let size = self.size.get();
        let cover_w = ((size.home_w as f64 * 1.4).round() as i32).clamp(220, 420);
        let cover_h = ((cover_w as f64 * 1.5).round() as i32).clamp(330, 630);
        let store = matches!(game.launch_mode, LaunchMode::Steam | LaunchMode::Epic);
        self.launch_overlay.show(
            &game,
            cover.as_deref(),
            logo.as_deref(),
            (cover_w, cover_h),
            self.lang.get(),
            self.reduce_motion(),
        );
        self.launch_overlay.set_cancel_visible(!store);
        self.launch_overlay.set_cancel_sensitive(false);
        *self.session_game.borrow_mut() = Some(game_id.to_string());
        self.session_running.set(false);
        self.session_hidden.set(false);
        self.session_store.set(store);
        self.session_pid.set(None);
        self.session_started.set(Some(Instant::now()));
        let token = self.session_token.get() + 1;
        self.session_token.set(token);
        self.start_session_tick();
        self.schedule_session_timeout(token);
        self.ui.launch_game(game_id);
    }

    pub(crate) fn launch_spawned(self: &Rc<Self>, game_id: &str, pid: Option<u32>) {
        if self.session_game.borrow().as_deref() != Some(game_id) {
            return;
        }
        self.session_pid.set(pid);
        if !self.session_store.get() {
            self.launch_overlay.set_cancel_sensitive(pid.is_some());
        }
    }

    pub(crate) fn launch_failed(self: &Rc<Self>, game_id: &str) {
        if self.session_game.borrow().as_deref() == Some(game_id) {
            self.finish_session(game_id);
        }
    }

    pub(crate) fn session_running(self: &Rc<Self>, game_id: &str) {
        if self.session_game.borrow().as_deref() == Some(game_id) {
            self.session_running.set(true);
        }
    }

    pub(crate) fn session_exited(self: &Rc<Self>, game_id: &str) {
        if self.session_game.borrow().as_deref() == Some(game_id) {
            self.finish_session(game_id);
        }
    }

    pub(crate) fn session_failed(self: &Rc<Self>, game_id: &str) {
        if self.session_game.borrow().as_deref() == Some(game_id) {
            self.finish_session(game_id);
        }
    }

    pub(crate) fn cancel_launch(self: &Rc<Self>) {
        let Some(game_id) = self.session_game.borrow().clone() else {
            return;
        };
        if self.session_hidden.get() {
            return;
        }
        // Store launches cannot be terminated safely: only dismiss the console
        // overlay and let the store client finish its work.
        if !self.session_store.get() {
            let Some(pid) = self.session_pid.get() else {
                return;
            };
            kill_process_group(pid);
            self.ui.cancel_game_session(&game_id);
        }
        self.launch_overlay.hide(self.reduce_motion());
        self.clear_session();
    }

    fn start_session_tick(self: &Rc<Self>) {
        self.stop_session_tick();
        let weak = Rc::downgrade(self);
        let token = self.session_token.get();
        let id = glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(bp) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if bp.session_token.get() != token
                || bp.session_game.borrow().is_none()
                || bp.session_hidden.get()
            {
                return glib::ControlFlow::Break;
            }
            let elapsed = bp
                .session_started
                .get()
                .map(|at| at.elapsed())
                .unwrap_or_default();
            if bp.session_running.get() && elapsed >= Duration::from_millis(1800) {
                bp.hide_for_game();
                return glib::ControlFlow::Break;
            }
            if elapsed >= Duration::from_secs(8) {
                bp.hide_for_game();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *self.session_tick.borrow_mut() = Some(id);
    }

    fn stop_session_tick(&self) {
        if let Some(id) = self.session_tick.borrow_mut().take() {
            id.remove();
        }
    }

    /// If a launch neither resolves nor fails within 30 s, restore the launcher
    /// instead of leaving the user without a window.
    fn schedule_session_timeout(self: &Rc<Self>, token: u64) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(30), move || {
            let Some(bp) = weak.upgrade() else {
                return;
            };
            if bp.session_token.get() != token || bp.session_game.borrow().is_none() {
                return;
            }
            if bp.session_running.get() {
                return;
            }
            bp.abandon_session();
        });
    }

    fn hide_for_game(self: &Rc<Self>) {
        if self.session_hidden.replace(true) {
            return;
        }
        self.stop_session_tick();
        self.stop_ticks();
        self.held.borrow_mut().clear();
        self.repeat.borrow_mut().clear();
        self.gamepads.drain();
        self.ui.pause_animations();
        // Minimize is ignored for fullscreen surfaces by some Wayland
        // compositors; unmapping the launcher is the reliable way to bring the
        // game forward. The fullscreen request is re-issued on restore.
        self.ui.window.set_visible(false);
    }

    fn restore_window(self: &Rc<Self>) {
        // Apply the fullscreen state while the surface is still unmapped: the
        // compositor then maps it directly in fullscreen, which works on
        // Wayland where a fullscreen request after mapping may be refused.
        if self.active.get() {
            self.ui.window.fullscreen();
        }
        self.ui.window.set_visible(true);
        self.ui.window.present();
        if self.active.get() {
            self.start_ticks();
            // Fullscreen can only be granted once the compositor gives the
            // launcher focus again; try once more after the game window has
            // released it.
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(350), move || {
                if let Some(bp) = weak.upgrade()
                    && bp.active.get()
                {
                    bp.ui.window.present();
                    bp.ui.window.fullscreen();
                }
            });
        }
        self.ui.resume_animations();
        self.gamepads.drain();
    }

    fn finish_session(self: &Rc<Self>, game_id: &str) {
        if self.session_game.borrow().as_deref() != Some(game_id) {
            return;
        }
        let hidden = self.session_hidden.get();
        self.clear_session();
        if hidden {
            self.restore_window();
        }
        self.launch_overlay.hide(self.reduce_motion());
        // Leave the user on the screen they launched from, with the same game
        // selected and focused, so retrying or browsing is immediate.
        self.home.set_selected_by_id(self, game_id);
        match self.screen.get() {
            Screen::Home => self.home.focus_selected(self),
            Screen::Detail => self.detail.show(self, game_id),
            Screen::Library | Screen::Search => {
                self.browser.set_selected_by_id(self, game_id);
                self.browser.focus_selected(self);
            }
            Screen::Settings => {}
        }
    }

    fn abandon_session(self: &Rc<Self>) {
        let Some(game_id) = self.session_game.borrow().clone() else {
            return;
        };
        let hidden = self.session_hidden.get();
        self.clear_session();
        if hidden {
            self.restore_window();
        }
        self.launch_overlay.hide(self.reduce_motion());
        self.toast(i18n::tr(self.lang.get(), "bp_launch_slow"));
        match self.screen.get() {
            Screen::Home => self.home.focus_selected(self),
            Screen::Detail => self.detail.show(self, &game_id),
            _ => {}
        }
    }

    fn clear_session(&self) {
        self.stop_session_tick();
        self.session_token.set(self.session_token.get() + 1);
        *self.session_game.borrow_mut() = None;
        self.session_running.set(false);
        self.session_hidden.set(false);
        self.session_store.set(false);
        self.session_pid.set(None);
        self.session_started.set(None);
    }

    fn activate(self: &Rc<Self>) {
        let ui = self.ui.clone();
        self.was_fullscreen.set(ui.window.is_fullscreen());
        let style = adw::StyleManager::default();
        self.color_scheme_before.set(style.color_scheme());
        style.set_color_scheme(adw::ColorScheme::ForceDark);
        self.active.set(true);
        self.ui.defer_desktop.set(true);
        self.seen_generation.set(ui.content_generation.get());
        self.lang.set(ui.lang());
        ui.pause_animations();
        ui.window.fullscreen();
        ui.app_stack.set_visible_child_name("bp");
        self.update_size(ui.window.width());
        self.apply_visual_settings();
        self.home.mark_dirty();
        self.browser.mark_dirty();
        self.show_screen(Screen::Home);
        self.update_clock();
        self.start_ticks();

        // Fullscreen changes the allocation after the compositor answers.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(180), move || {
            if let Some(bp) = weak.upgrade()
                && bp.active.get()
            {
                bp.update_size(bp.ui.window.width());
            }
        });
        let cache = ui.state.borrow().dirs.backdrop_cache_dir();
        std::thread::Builder::new()
            .name("launcherx-backdrop-prune".into())
            .spawn(move || backdrop::prune(&cache))
            .ok();
    }

    fn deactivate(self: &Rc<Self>) {
        if !self.active.replace(false) {
            return;
        }
        self.stop_ticks();
        self.held.borrow_mut().clear();
        self.repeat.borrow_mut().clear();
        // Drop the large artwork textures while the desktop is on screen: the
        // interface is re-entered through the normal selection path anyway.
        self.bg_cover.hide(0);
        self.clear_colors();
        self.bg_hero.hide(0);
        self.home_blur.hide(0);
        self.home_blur_panel.set_opacity(0.0);
        self.home_scrim.set_opacity(0.0);
        self.bg_hero_scrim.set_opacity(0.0);
        *self.bg_game.borrow_mut() = None;
        *self.hero_game.borrow_mut() = None;
        *self.home_blur_game.borrow_mut() = None;
        self.ui.app_stack.set_visible_child_name("desktop");
        if !self.was_fullscreen.get() {
            self.ui.window.unfullscreen();
        }
        adw::StyleManager::default().set_color_scheme(self.color_scheme_before.get());
        // The desktop was intentionally left unbuilt while Big Picture was
        // visible. Populate it on the next frame, once the desktop page has
        // painted, instead of blocking the fullscreen transition.
        self.ui.defer_desktop.set(false);
        let ui = self.ui.clone();
        glib::timeout_add_local_once(Duration::from_millis(16), move || {
            ui.rebuild();
        });
        self.ui.resume_animations();
    }

    fn start_ticks(self: &Rc<Self>) {
        self.stop_ticks();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(Duration::from_millis(33), move || {
            let Some(bp) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !bp.active.get() {
                return glib::ControlFlow::Break;
            }
            bp.input_tick();
            glib::ControlFlow::Continue
        });
        *self.tick.borrow_mut() = Some(id);

        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(Duration::from_millis(450), move || {
            let Some(bp) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !bp.active.get() {
                return glib::ControlFlow::Break;
            }
            bp.slow_tick();
            glib::ControlFlow::Continue
        });
        *self.slow_tick.borrow_mut() = Some(id);
    }

    fn stop_ticks(self: &Rc<Self>) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
        if let Some(id) = self.slow_tick.borrow_mut().take() {
            id.remove();
        }
    }

    fn input_tick(self: &Rc<Self>) {
        if self.session_hidden.get() {
            self.gamepads.drain();
            return;
        }
        for event in self.gamepads.poll() {
            self.handle_pad_event(event);
        }
        let now = Instant::now();
        let repeat = {
            let held = self.held.borrow();
            held.last().copied().filter(|direction| {
                self.repeat
                    .borrow()
                    .get(direction)
                    .is_some_and(|at| now >= *at)
            })
        };
        if let Some(direction) = repeat {
            self.navigate(direction);
            self.repeat
                .borrow_mut()
                .insert(direction, now + Duration::from_millis(105));
        }
    }

    fn handle_pad_event(self: &Rc<Self>, event: PadEvent) {
        if self.session_hidden.get() {
            return;
        }
        if self.launch_overlay.is_visible() || self.session_game.borrow().is_some() {
            if let PadEvent::Button {
                button: Button::East | Button::Back,
                pressed: true,
            } = event
            {
                self.cancel_launch();
            }
            return;
        }
        match event {
            PadEvent::Connected { name } => {
                let mut controllers = self.controllers.borrow_mut();
                if !controllers.contains(&name) {
                    controllers.push(name);
                }
                drop(controllers);
                self.settings
                    .set_controller_status(&self.controller_status());
            }
            PadEvent::Disconnected { name } => {
                self.controllers.borrow_mut().retain(|item| item != &name);
                self.held.borrow_mut().clear();
                self.repeat.borrow_mut().clear();
                self.settings
                    .set_controller_status(&self.controller_status());
            }
            PadEvent::Direction { direction, pressed } => {
                if pressed {
                    let mut held = self.held.borrow_mut();
                    if !held.contains(&direction) {
                        held.push(direction);
                    }
                    drop(held);
                    self.repeat
                        .borrow_mut()
                        .insert(direction, Instant::now() + Duration::from_millis(380));
                    self.navigate(direction);
                } else {
                    self.held.borrow_mut().retain(|item| *item != direction);
                    self.repeat.borrow_mut().remove(&direction);
                }
            }
            PadEvent::Button { button, pressed } => {
                if !pressed {
                    return;
                }
                match button {
                    Button::South => self.confirm(),
                    Button::East | Button::Back => self.back(),
                    Button::North => self.open_search(),
                    Button::LeftBumper => self.cycle_section(-1),
                    Button::RightBumper => self.cycle_section(1),
                    Button::Start => self.toggle_settings(),
                    Button::West | Button::Guide | Button::LeftStick | Button::RightStick => {}
                }
            }
            PadEvent::Trigger { right, pressed } => {
                if pressed && self.screen.get() == Screen::Library {
                    self.browser.shift_filter(self, if right { 1 } else { -1 });
                }
            }
        }
    }

    fn navigate(self: &Rc<Self>, direction: Direction) {
        match self.screen.get() {
            Screen::Home => self.home.navigate(self, direction),
            Screen::Library | Screen::Search => self.browser.navigate(self, direction),
            Screen::Detail => self.detail.navigate(self, direction),
            Screen::Settings => self.settings.navigate(self, direction),
        }
    }

    fn confirm(self: &Rc<Self>) {
        if let Some(focus) = gtk::prelude::RootExt::focus(&self.ui.window)
            && focus.is::<gtk::Button>()
        {
            focus.activate();
            return;
        }
        match self.screen.get() {
            Screen::Home => {
                if let Some(id) = self.home.selected_id() {
                    self.open_detail(&id);
                }
            }
            Screen::Library | Screen::Search => {
                if self.browser.text_focused() {
                    self.browser.focus_results(self);
                } else if let Some(id) = self.browser.selected_id() {
                    self.open_detail(&id);
                }
            }
            Screen::Detail => self.detail.activate_focused(self),
            Screen::Settings => self.settings.activate_focused(self),
        }
    }

    fn back(self: &Rc<Self>) {
        match self.screen.get() {
            Screen::Home => self.deactivate(),
            Screen::Library => self.show_screen(Screen::Home),
            Screen::Search | Screen::Settings | Screen::Detail => {
                let previous = self.previous.get();
                if previous == self.screen.get() {
                    self.show_screen(Screen::Home);
                } else {
                    self.show_screen(previous);
                }
            }
        }
    }

    fn cycle_section(self: &Rc<Self>, delta: i32) {
        if self.screen.get() == Screen::Detail {
            return;
        }
        let sections = [Screen::Home, Screen::Library];
        let current = self.screen.get();
        let index = sections
            .iter()
            .position(|screen| *screen == current)
            .unwrap_or(0) as i32;
        let next = (index + delta).rem_euclid(sections.len() as i32) as usize;
        self.show_screen(sections[next]);
    }

    fn open_search(self: &Rc<Self>) {
        if self.screen.get() != Screen::Search {
            self.previous.set(if self.screen.get() == Screen::Detail {
                Screen::Library
            } else {
                self.screen.get()
            });
        }
        self.show_screen(Screen::Search);
        self.browser.focus_search();
    }

    fn toggle_settings(self: &Rc<Self>) {
        if self.screen.get() == Screen::Settings {
            self.back();
        } else {
            self.previous.set(self.screen.get());
            self.show_screen(Screen::Settings);
        }
    }

    fn open_detail(self: &Rc<Self>, game_id: &str) {
        if self.ui.state.borrow().library.game(game_id).is_none() {
            return;
        }
        if self.screen.get() != Screen::Detail {
            self.previous.set(self.screen.get());
        }
        self.detail.show(self, game_id);
        self.screen.set(Screen::Detail);
        self.stack.set_transition_type(if self.reduce_motion() {
            gtk::StackTransitionType::None
        } else {
            gtk::StackTransitionType::SlideUp
        });
        self.stack
            .set_visible_child_name(Screen::Detail.stack_name());
        self.update_home_layers();
        self.refresh_hero_for_selection();
        self.update_nav();
        // Wait for the stack to map the page: opacity animations on an unmapped
        // widget would never receive a frame clock tick.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(16), move || {
            if let Some(bp) = weak.upgrade()
                && bp.active.get()
                && bp.screen.get() == Screen::Detail
            {
                bp.detail.animate_enter(&bp);
            }
        });
    }

    /// Starts a short window where focus-driven selection changes are ignored.
    /// GTK focuses the first focusable child of a page when the stack remaps
    /// it; without this, returning from Detail reset the selection to the first
    /// game before `focus_selected` could restore the real one.
    fn begin_selection_restore(self: &Rc<Self>) {
        let token = self.restore_token.get() + 1;
        self.restore_token.set(token);
        self.restoring.set(true);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(260), move || {
            if let Some(bp) = weak.upgrade()
                && bp.restore_token.get() == token
            {
                bp.restoring.set(false);
            }
        });
    }

    fn show_screen(self: &Rc<Self>, screen: Screen) {
        if screen == Screen::Detail {
            return;
        }
        self.begin_selection_restore();
        let old = self.screen.get();
        self.screen.set(screen);
        self.stack.set_transition_type(match (old, screen) {
            (Screen::Detail, _) if !self.reduce_motion() => gtk::StackTransitionType::SlideDown,
            _ => gtk::StackTransitionType::Crossfade,
        });
        if let Some(mode) = screen.browser_mode() {
            self.browser.set_mode(self, mode);
        }
        if screen == Screen::Home {
            self.home.ensure_built(self);
        }
        if screen == Screen::Settings {
            self.settings.refresh(self);
            self.settings
                .set_controller_status(&self.controller_status());
        }
        self.stack.set_visible_child_name(screen.stack_name());
        self.update_home_layers();
        self.update_nav();
        if screen == Screen::Settings {
            self.hide_hero();
        } else if screen != Screen::Detail {
            self.refresh_hero_for_selection();
        }
        if let Some(id) = self.selected_game_id() {
            self.request_backdrop(&id);
        } else {
            self.clear_backdrop();
            self.clear_colors();
        }
        match screen {
            Screen::Home => self.home.focus_selected(self),
            Screen::Library => self.browser.focus_selected(self),
            Screen::Search => {
                if old == Screen::Detail {
                    self.browser.focus_results(self);
                } else {
                    self.browser.focus_search();
                }
            }
            Screen::Settings => self.settings.focus_first(),
            Screen::Detail => {}
        }
    }

    pub(crate) fn card_activated(self: &Rc<Self>, game_id: &str) {
        match self.screen.get() {
            Screen::Home => self.home.set_selected_by_id(self, game_id),
            Screen::Library | Screen::Search => self.browser.set_selected_by_id(self, game_id),
            _ => {}
        }
        self.open_detail(game_id);
    }

    pub(crate) fn card_focused(self: &Rc<Self>, game_id: &str) {
        // While a page is being remapped, GTK may focus its first card before
        // the real selection is restored. Ignore only that mismatched focus;
        // normal navigation updates the selection before grabbing focus.
        if self.restoring.get() {
            let selected = match self.screen.get() {
                Screen::Home => self.home.selected_id(),
                Screen::Library | Screen::Search => self.browser.selected_id(),
                _ => None,
            };
            if selected.as_deref() != Some(game_id) {
                return;
            }
        }
        match self.screen.get() {
            Screen::Home => {
                // The rail's own settle updates the cover, hero and title once
                // the selection stops; focus must not churn them.
                self.home.set_selected_by_id(self, game_id);
                return;
            }
            Screen::Library | Screen::Search => self.browser.set_selected_by_id(self, game_id),
            _ => return,
        }
        self.request_backdrop(game_id);
        self.ensure_artwork(game_id);
    }

    pub(crate) fn card_hover(self: &Rc<Self>, game_id: &str) {
        if self.screen.get() == Screen::Home {
            // Hover only previews the text panel, and only after a short beat;
            // the artwork follows the settled selection.
            self.home.hover_info(self, game_id);
            return;
        }
        self.request_backdrop(game_id);
        self.apply_cached_hero(game_id);
    }

    pub(crate) fn card_hover_end(self: &Rc<Self>) {
        if let Some(id) = self.selected_game_id() {
            if self.screen.get() == Screen::Home {
                self.home.end_hover_info(self);
                return;
            }
            self.request_backdrop(&id);
            self.apply_cached_hero(&id);
        }
    }

    pub(crate) fn lang(&self) -> Lang {
        self.lang.get()
    }

    pub(crate) fn reduce_motion(&self) -> bool {
        self.ui.state.borrow().settings.big_picture_reduce_motion
    }

    pub(crate) fn schedule_relayout(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(260), move || {
            if let Some(bp) = weak.upgrade()
                && bp.active.get()
            {
                bp.last_width.set(0);
                bp.update_size(bp.ui.window.width());
            }
        });
    }

    fn update_nav(self: &Rc<Self>) {
        let screen = self.screen.get();
        self.topbar.home.set_active(screen == Screen::Home);
        self.topbar.library.set_active(screen == Screen::Library);
        self.topbar.search.set_active(screen == Screen::Search);
        self.topbar.settings.set_active(screen == Screen::Settings);
    }

    pub(crate) fn refresh_content(self: &Rc<Self>) {
        let lang = self.ui.lang();
        self.lang.set(lang);
        self.home.mark_dirty();
        if self.screen.get() == Screen::Home {
            self.home.ensure_built(self);
            self.home.focus_selected(self);
        }
        if self.screen.get().browser_mode().is_some() {
            self.browser.refresh_items(self);
        } else {
            self.browser.mark_dirty();
        }
        if self.screen.get() == Screen::Detail {
            self.detail.refresh(self);
        }
        if self.screen.get() == Screen::Settings {
            self.settings.refresh(self);
        }
        self.update_nav();
        if let Some(id) = self.selected_game_id() {
            self.refresh_backdrop_for(&id);
            self.refresh_hero_for_selection();
        }
    }

    pub(crate) fn refresh_game(self: &Rc<Self>, game_id: &str) {
        self.home.refresh_game(self, game_id);
        self.browser.refresh_game(self, game_id);
        if self.screen.get() == Screen::Detail
            && self.detail.current_id().as_deref() == Some(game_id)
        {
            self.detail.refresh(self);
        }
        if self.bg_game.borrow().as_deref() == Some(game_id) {
            // Force a new backdrop when the cover of the selected game changed.
            *self.bg_game.borrow_mut() = None;
            self.request_backdrop(game_id);
        }
        if self.colors_game.borrow().as_deref() == Some(game_id) {
            *self.colors_game.borrow_mut() = None;
            self.request_cover_colors(game_id);
        }
    }

    fn slow_tick(self: &Rc<Self>) {
        self.update_clock();
        let generation = self.ui.content_generation.get();
        if generation != self.seen_generation.get() {
            self.seen_generation.set(generation);
            self.refresh_content();
        }
        let width = self.ui.window.width();
        if width > 0 && (width - self.last_width.get()).abs() > 120 {
            self.update_size(width);
        }
        self.home.update_statuses(self);
        self.browser.update_statuses(self);
        if self.screen.get() == Screen::Detail && !self.detail.update_status(self) {
            self.back();
        }
        self.settings
            .set_controller_status(&self.controller_status());
    }

    fn update_size(self: &Rc<Self>, width: i32) {
        self.update_background_size(width);
        // The Home anchor/hero padding follows the exact window width even when
        // the card grid metrics do not change.
        self.home.set_padding(self);
        let cover_scale = self.ui.state.borrow().settings.big_picture_cover_scale;
        let size = BpSize::compute(width, cover_scale);
        self.last_width.set(width);
        // One content axis for the top bar, Home, Library, Detail and Settings.
        // It follows the window width even when the card metrics do not change.
        apply_margins(
            &self.content,
            &self.home.page,
            self.topbar.root.upcast_ref(),
            &[
                self.browser.page.upcast_ref(),
                self.detail.page.upcast_ref(),
                self.settings.page.upcast_ref(),
            ],
            size.margin,
            home::content_padding(width).round() as i32,
        );
        if size.grid_w == self.size.get().grid_w
            && size.home_w == self.size.get().home_w
            && size.margin == self.size.get().margin
        {
            return;
        }
        self.size.set(size);
        apply_tier(&self.root, size.tier);
        self.home.rebuild(self);
        self.browser.layout_changed(self);
        self.detail.layout_changed(self);
    }

    fn update_background_size(self: &Rc<Self>, width: i32) {
        // GtkOverlay allocates the main child its natural size. Giving the
        // background layers the window size makes both the blurred art and the
        // dimming gradient fill the screen instead of appearing as a small
        // centred thumbnail.
        let width = width.max(1);
        let height = self.ui.window.height().max(1);
        let mut sized = vec![
            self.bg_base.clone().upcast::<gtk::Widget>(),
            self.bg_dim.clone().upcast::<gtk::Widget>(),
            self.bg_hero_scrim.clone().upcast::<gtk::Widget>(),
        ];
        sized.extend(self.bg_colors.iter().cloned().map(|layer| layer.upcast()));
        for widget in sized {
            widget.set_size_request(width, height);
        }
        self.bg_cover.set_size_request(width, height);
        self.bg_hero.set_size_request(width, height);
        // The frosted sheet covers the title/Play column. Scaling it with the
        // window keeps the composition intact from 720p to 4K.
        let panel_width = ((width as f64 * 0.56).round() as i32).clamp(440, 1400);
        self.home_blur_panel.set_size_request(panel_width, height);
        self.home_blur.set_size_request(panel_width, height);
        self.home_scrim.set_size_request(width, height);
        self.launch_overlay.root.set_size_request(width, height);
    }

    fn apply_visual_settings(self: &Rc<Self>) {
        let (reduce, dim, dynamic) = {
            let settings = self.ui.state.borrow();
            (
                settings.settings.big_picture_reduce_motion,
                settings.settings.big_picture_background_dim,
                settings.settings.big_picture_dynamic_background,
            )
        };
        if reduce {
            self.root.add_css_class("bp-reduce-motion");
            self.stack.set_transition_duration(0);
        } else {
            self.root.remove_css_class("bp-reduce-motion");
            self.stack.set_transition_duration(380);
        }
        self.browser.set_motion(reduce);
        self.bg_dim.set_opacity(dim.clamp(0.0, 0.95));
        if !dynamic {
            *self.bg_game.borrow_mut() = None;
            self.clear_backdrop();
            self.hide_hero();
        } else if self.bg_hero.opacity() > 0.0 {
            self.hero_scrim_fade
                .to(dim.max(0.35), if reduce { 0 } else { 320 });
        }
        self.update_home_layers();
        if dynamic
            && self.screen.get() == Screen::Home
            && let Some(id) = self.home.selected_id()
        {
            self.request_home_blur(&id);
        }
    }

    fn selected_game_id(&self) -> Option<String> {
        match self.screen.get() {
            Screen::Home => self.home.selected_id(),
            Screen::Library | Screen::Search => self.browser.selected_id(),
            Screen::Detail => self.detail.current_id(),
            Screen::Settings => None,
        }
    }

    pub(crate) fn request_backdrop(self: &Rc<Self>, game_id: &str) {
        match self.screen.get() {
            Screen::Home => self.request_cover_backdrop(game_id),
            Screen::Library | Screen::Search => {
                self.clear_backdrop();
                self.request_cover_colors(game_id);
            }
            Screen::Detail | Screen::Settings => {
                self.clear_backdrop();
                self.clear_colors();
            }
        }
    }

    /// Blurred cover behind the Home hero. Library and Detail never show it.
    fn request_cover_backdrop(&self, game_id: &str) {
        let dynamic = self
            .ui
            .state
            .borrow()
            .settings
            .big_picture_dynamic_background;
        if !dynamic {
            return;
        }
        if self.bg_game.borrow().as_deref() == Some(game_id) {
            return;
        }
        let Some(game) = self.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        let Some(path) = self.ui.cover_path_for_game(&game, false) else {
            *self.bg_game.borrow_mut() = Some(game_id.to_string());
            self.clear_backdrop();
            return;
        };
        *self.bg_game.borrow_mut() = Some(game_id.to_string());
        let generation = self.bg_generation.get() + 1;
        self.bg_generation.set(generation);
        self.backdrop_pool.request(game_id, generation, &path);
    }

    /// Library/Search backdrop: a flat gradient sampled from the cover, so the
    /// artwork never competes with the grid and only Home keeps the cover.
    fn request_cover_colors(&self, game_id: &str) {
        let dynamic = self
            .ui
            .state
            .borrow()
            .settings
            .big_picture_dynamic_background;
        if !dynamic {
            self.clear_colors();
            return;
        }
        if self.colors_game.borrow().as_deref() == Some(game_id) {
            return;
        }
        let Some(game) = self.ui.state.borrow().library.game(game_id).cloned() else {
            self.clear_colors();
            return;
        };
        let Some(path) = self.ui.cover_path_for_game(&game, false) else {
            self.clear_colors();
            return;
        };
        *self.colors_game.borrow_mut() = Some(game_id.to_string());
        let generation = self.colors_generation.get() + 1;
        self.colors_generation.set(generation);
        self.palette_pool.request(game_id, generation, &path);
    }

    pub(crate) fn apply_cover_colors(
        &self,
        game_id: &str,
        generation: u64,
        colors: Option<(u32, u32)>,
    ) {
        if generation != self.colors_generation.get()
            || self.colors_game.borrow().as_deref() != Some(game_id)
        {
            return;
        }
        let Some((top, bottom)) = colors else {
            self.clear_colors();
            return;
        };
        let incoming = 1 - self.colors_active.get();
        let class = if incoming == 0 {
            "bp-cover-colors-a"
        } else {
            "bp-cover-colors-b"
        };
        let css = format!(
            ".{class} {{ background-image: linear-gradient(150deg, #{top:06x} 0%, #{bottom:06x} 100%); }}"
        );
        self.color_providers[incoming].load_from_string(&css);
        let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
        let duration = if reduce { 0 } else { BACKGROUND_FADE_MS };
        self.colors_fades[incoming].to(1.0, duration);
        self.colors_fades[self.colors_active.get()].to(0.0, duration);
        self.colors_active.set(incoming);
    }

    fn clear_colors(&self) {
        self.colors_generation.set(self.colors_generation.get() + 1);
        *self.colors_game.borrow_mut() = None;
        let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
        let duration = if reduce { 0 } else { BACKGROUND_FADE_MS };
        for fade in &self.colors_fades {
            fade.to(0.0, duration);
        }
    }

    pub(crate) fn preview_game(self: &Rc<Self>, game_id: &str) {
        self.request_backdrop(game_id);
        match self.screen.get() {
            Screen::Home => self.clear_colors(),
            Screen::Library | Screen::Search => {
                self.hide_hero();
                self.update_home_layers();
            }
            Screen::Detail => {
                self.clear_colors();
                self.apply_cached_hero(game_id);
            }
            Screen::Settings => {
                self.clear_colors();
                self.hide_hero();
            }
        }
    }

    /// Returns to the neutral gradient when the current list has no games.
    pub(crate) fn clear_background(self: &Rc<Self>) {
        *self.bg_game.borrow_mut() = None;
        self.clear_backdrop();
        self.clear_colors();
        self.hide_hero();
    }

    /// Recomputes the backdrop for the current selection. Used when the
    /// dynamic-background switch is turned back on.
    pub(crate) fn refresh_background(self: &Rc<Self>) {
        *self.bg_game.borrow_mut() = None;
        if let Some(id) = self.selected_game_id() {
            self.request_backdrop(&id);
        } else {
            self.clear_backdrop();
        }
    }

    pub(crate) fn asset_paths(&self, game_id: &str) -> ArtworkPaths {
        self.artwork
            .borrow()
            .get(game_id)
            .cloned()
            .unwrap_or_default()
            .existing()
    }

    /// Fetches the hero/logo/icon for a game if they are not cached yet.
    pub(crate) fn ensure_artwork(self: &Rc<Self>, game_id: &str) {
        let (game, key) = {
            let state = self.ui.state.borrow();
            let Some(game) = state.library.game(game_id).cloned() else {
                return;
            };
            (game, state.settings.sgdb_key())
        };
        self.apply_cached_hero(game_id);
        let paths = self.asset_paths(game_id);
        if paths.hero.is_some() && paths.logo.is_some() && paths.icon.is_some() {
            return;
        }
        let Some(key) = key else {
            return;
        };
        if !self
            .artwork_requested
            .borrow_mut()
            .insert(game_id.to_string())
        {
            return;
        }
        self.artwork_fetcher.request(&game, &key);
        // A request can be coalesced away while the user scrolls. Release the
        // per-game guard after a short delay so selecting it again retries.
        let weak = Rc::downgrade(self);
        let id = game_id.to_string();
        glib::timeout_add_local_once(Duration::from_secs(20), move || {
            if let Some(bp) = weak.upgrade() {
                bp.artwork_requested.borrow_mut().remove(&id);
            }
        });
    }

    pub(crate) fn apply_artwork(
        self: &Rc<Self>,
        game_id: &str,
        paths: ArtworkPaths,
        error: Option<String>,
    ) {
        if let Some(error) = error {
            tracing::debug!("artwork for {game_id}: {error}");
        }
        self.artwork_requested.borrow_mut().remove(game_id);
        let paths = paths.existing();
        if !paths.is_empty() {
            self.artwork
                .borrow_mut()
                .insert(game_id.to_string(), paths.clone());
        }
        self.home.apply_artwork(self, game_id, &paths);
        self.detail.apply_artwork(self, game_id, &paths);
        if self.current_presented_game().as_deref() == Some(game_id)
            && matches!(self.screen.get(), Screen::Home | Screen::Detail)
        {
            let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
            self.apply_hero(game_id, paths.hero.as_deref(), reduce);
        }
    }

    fn current_presented_game(&self) -> Option<String> {
        match self.screen.get() {
            Screen::Home => self.home.background_game_id(),
            _ => self.selected_game_id(),
        }
    }

    pub(crate) fn refresh_hero_for_selection(self: &Rc<Self>) {
        if !matches!(self.screen.get(), Screen::Home | Screen::Detail) {
            self.hide_hero();
            return;
        }
        let dynamic = self
            .ui
            .state
            .borrow()
            .settings
            .big_picture_dynamic_background;
        if !dynamic {
            self.hide_hero();
            return;
        }
        let Some(id) = self.selected_game_id() else {
            self.hide_hero();
            return;
        };
        self.apply_cached_hero(&id);
    }

    pub(crate) fn apply_cached_hero(self: &Rc<Self>, game_id: &str) {
        let (dynamic, dim, reduce) = {
            let state = self.ui.state.borrow();
            (
                state.settings.big_picture_dynamic_background,
                state.settings.big_picture_background_dim.clamp(0.0, 0.95),
                state.settings.big_picture_reduce_motion,
            )
        };
        if !matches!(self.screen.get(), Screen::Home | Screen::Detail) || !dynamic {
            self.hide_hero();
            return;
        }
        if self.hero_game.borrow().as_deref() == Some(game_id) && self.bg_hero.opacity() > 0.0 {
            self.hero_scrim_fade
                .to(dim.max(0.35), if reduce { 0 } else { HERO_FADE_MS });
            self.request_home_blur(game_id);
            return;
        }
        let paths = self.asset_paths(game_id);
        self.apply_hero(game_id, paths.hero.as_deref(), reduce);
    }

    /// Keeps the frosted Home sheet in sync with the visible screen: only Home
    /// and Detail have it, and only when the dynamic background is enabled.
    fn update_home_layers(&self) {
        // The left glass sheet is shared by Home and the game detail screen:
        // both put text over the hero, and the blurred copy keeps the clear
        // logo readable. Library/Settings keep the sharp artwork only.
        let show = matches!(self.screen.get(), Screen::Home | Screen::Detail);
        let (dynamic, reduce) = {
            let state = self.ui.state.borrow();
            (
                state.settings.big_picture_dynamic_background,
                state.settings.big_picture_reduce_motion,
            )
        };
        let duration = if reduce { 0 } else { HOME_FADE_MS };
        // Fade instead of toggling visibility, so the left column never pops
        // when the user moves between Home/Detail and the library.
        self.home_scrim_fade
            .to(if show { 1.0 } else { 0.0 }, duration);
        self.home_panel_fade
            .to(if show && dynamic { 1.0 } else { 0.0 }, duration);
    }

    /// Requests a heavily blurred copy of the hero for the left glass sheet.
    /// The worker is coalescing, so moving quickly across the strip only builds
    /// the last visible game.
    fn request_home_blur(&self, game_id: &str) {
        let (show, dynamic) = {
            let state = self.ui.state.borrow();
            (
                matches!(self.screen.get(), Screen::Home | Screen::Detail),
                state.settings.big_picture_dynamic_background,
            )
        };
        if !show || !dynamic {
            return;
        }
        if self.home_blur_game.borrow().as_deref() == Some(game_id) {
            // Already displayed or already being prepared: a second request
            // would only invalidate the in-flight generation.
            return;
        }
        // Never keep the previous game's blurred sheet under the new hero
        // while its own blur is still being prepared: that is exactly the
        // "two backgrounds mixed together" artifact.
        self.home_blur.reset();
        let paths = self.asset_paths(game_id);
        let Some(hero) = paths.hero else {
            // The new game has no hero: the previous game's blurred sheet must
            // never stay on screen next to unrelated artwork.
            *self.home_blur_game.borrow_mut() = None;
            self.home_blur_generation
                .set(self.home_blur_generation.get() + 1);
            self.home_blur.reset();
            return;
        };
        *self.home_blur_game.borrow_mut() = Some(game_id.to_string());
        let generation = self.home_blur_generation.get() + 1;
        self.home_blur_generation.set(generation);
        self.home_blur_pool.request(game_id, generation, &hero);
    }

    pub(crate) fn apply_home_blur(
        self: &Rc<Self>,
        game_id: &str,
        generation: u64,
        path: Option<PathBuf>,
    ) {
        if generation != self.home_blur_generation.get()
            || self.home_blur_game.borrow().as_deref() != Some(game_id)
        {
            return;
        }
        let Some(path) = path else {
            // Let a later selection retry the sheet instead of caching the
            // failure forever.
            *self.home_blur_game.borrow_mut() = None;
            return;
        };
        let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
        self.home_blur
            .show(&path, if reduce { 0 } else { HOME_FADE_MS });
    }

    fn apply_hero(self: &Rc<Self>, game_id: &str, path: Option<&std::path::Path>, reduce: bool) {
        let Some(path) = path else {
            self.hide_hero();
            return;
        };
        *self.hero_game.borrow_mut() = Some(game_id.to_string());
        self.bg_hero
            .show(path, if reduce { 0 } else { HERO_FADE_MS });
        let dim = self
            .ui
            .state
            .borrow()
            .settings
            .big_picture_background_dim
            .clamp(0.0, 0.95);
        self.hero_scrim_fade
            .to(dim.max(0.35), if reduce { 0 } else { HERO_FADE_MS });
        self.request_home_blur(game_id);
    }

    fn hide_hero(self: &Rc<Self>) {
        *self.hero_game.borrow_mut() = None;
        let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
        let duration = if reduce { 0 } else { HERO_FADE_MS };
        self.bg_hero.hide(duration);
        self.hero_scrim_fade.to(0.0, duration);
        // The glass sheet is derived from the hero, so it leaves with it.
        self.home_blur_generation
            .set(self.home_blur_generation.get() + 1);
        *self.home_blur_game.borrow_mut() = None;
        self.home_blur.hide(duration);
    }

    fn clear_backdrop(&self) {
        self.bg_generation.set(self.bg_generation.get() + 1);
        let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
        self.bg_cover
            .hide(if reduce { 0 } else { BACKGROUND_FADE_MS });
    }

    /// Drops an in-flight cover backdrop request without hiding what is
    /// already on screen. Called when the Home selection starts moving again.
    pub(crate) fn cancel_pending_backdrop(&self) {
        self.bg_generation.set(self.bg_generation.get() + 1);
    }

    pub(crate) fn apply_backdrop(
        self: &Rc<Self>,
        game_id: &str,
        generation: u64,
        path: Option<PathBuf>,
    ) {
        if generation != self.bg_generation.get()
            || self.bg_game.borrow().as_deref() != Some(game_id)
        {
            return;
        }
        match path {
            Some(path) => {
                let reduce = self.ui.state.borrow().settings.big_picture_reduce_motion;
                self.bg_cover
                    .show(&path, if reduce { 0 } else { BACKGROUND_FADE_MS });
            }
            None => self.clear_backdrop(),
        }
    }

    fn refresh_backdrop_for(self: &Rc<Self>, game_id: &str) {
        if self.bg_game.borrow().as_deref() == Some(game_id) {
            *self.bg_game.borrow_mut() = None;
            self.request_backdrop(game_id);
        }
    }

    pub(crate) fn controller_status(&self) -> String {
        let controllers = self.controllers.borrow();
        match controllers.as_slice() {
            [] => i18n::tr(self.lang.get(), "bp_no_controller").to_string(),
            [name] => format!(
                "{name} · {}",
                i18n::tr(self.lang.get(), "bp_controller_connected")
            ),
            names => format!(
                "{name} +{}",
                names.len() - 1,
                name = names.first().map(String::as_str).unwrap_or("")
            ),
        }
    }

    fn update_clock(self: &Rc<Self>) {
        let Ok(now) = glib::DateTime::now_local() else {
            return;
        };
        let Ok(text) = now.format("%H:%M") else {
            return;
        };
        if self.topbar.clock.label().as_str() != text.as_str() {
            self.topbar.clock.set_label(&text);
        }
    }

    fn text_input_focused(&self) -> bool {
        gtk::prelude::RootExt::focus(&self.ui.window)
            .is_some_and(|widget| widget.downcast_ref::<gtk::Text>().is_some())
    }
}

/// Formats a unix timestamp using the same locale convention as the rest of the
/// app, without adding a date-time dependency.
pub(crate) fn format_timestamp(unix: i64, lang: Lang) -> Option<String> {
    if unix <= 0 {
        return None;
    }
    let date = glib::DateTime::from_unix_local(unix).ok()?;
    let format = match lang {
        Lang::It => "%d/%m/%Y",
        Lang::En => "%Y-%m-%d",
    };
    date.format(format).ok().map(|value| value.to_string())
}

fn build_topbar(lang: Lang) -> TopBar {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .css_classes(["bp-topbar"])
        .build();

    let nav_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .css_classes(["bp-nav"])
        .build();
    let home = nav_button(i18n::tr(lang, "bp_home"));
    let library = nav_button(i18n::tr(lang, "bp_library"));
    nav_box.append(&home);
    nav_box.append(&library);
    root.append(&nav_box);
    let spacer = gtk::Box::builder().hexpand(true).build();
    root.append(&spacer);

    let search = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(i18n::tr(lang, "bp_search"))
        .css_classes(["bp-icon-button"])
        .build();
    root.append(&search);
    let settings = gtk::ToggleButton::builder()
        .icon_name("emblem-system-symbolic")
        .tooltip_text(i18n::tr(lang, "bp_settings"))
        .css_classes(["bp-icon-button"])
        .build();
    root.append(&settings);

    let exit = gtk::Button::builder()
        .icon_name("application-exit-symbolic")
        .tooltip_text(i18n::tr(lang, "exit_big_picture"))
        .css_classes(["bp-icon-button"])
        .build();
    root.append(&exit);

    let clock = gtk::Label::builder()
        .label("")
        .xalign(1.0)
        .valign(gtk::Align::Center)
        .css_classes(["bp-clock"])
        .build();
    root.append(&clock);

    TopBar {
        root,
        home,
        library,
        search,
        settings,
        clock,
        exit,
    }
}

fn nav_button(label: &str) -> gtk::ToggleButton {
    gtk::ToggleButton::builder()
        .label(label)
        .css_classes(["bp-nav-button"])
        .build()
}

/// Keeps the vertical frame margins on the whole interface, but not the
/// horizontal ones: Big Picture pages manage their own left/right padding so the
/// Home rail can span the full window and show cards to the left of the anchor.
///
/// The horizontal gutter is the same `content_padding` used by the Home rail,
/// so the top bar, the Home hero, the library grid and every other page share
/// one symmetric content axis.
fn apply_margins(
    content: &gtk::Box,
    home: &gtk::Overlay,
    topbar: &gtk::Widget,
    pages: &[&gtk::Widget],
    margin: i32,
    inset: i32,
) {
    content.set_margin_top((margin as f64 * 0.6).round() as i32);
    content.set_margin_bottom((margin as f64 * 0.5).round() as i32);
    content.set_margin_start(0);
    content.set_margin_end(0);
    // The top bar has 4 px of its own CSS padding; subtract it from the margin
    // so the visible pill edges sit exactly on the shared content axis.
    let topbar_inset = (inset - 4).max(0);
    topbar.set_margin_start(topbar_inset);
    topbar.set_margin_end(topbar_inset);
    for page in pages {
        page.set_margin_start(inset);
        page.set_margin_end(inset);
    }
    // The Home page is deliberately full-bleed: its rail anchors and hero
    // padding are applied inside the page with `content_padding`.
    home.set_margin_start(0);
    home.set_margin_end(0);
}

fn apply_tier(root: &gtk::Overlay, tier: u8) {
    for level in 1..=3 {
        root.remove_css_class(&format!("bp-tier-{level}"));
    }
    root.add_css_class(&format!("bp-tier-{tier}"));
}

fn upgrade<F: FnOnce(&Rc<BigPicture>)>(weak: &std::rc::Weak<BigPicture>, f: F) {
    if let Some(bp) = weak.upgrade() {
        f(&bp);
    }
}

/// Terminates a direct launch and its Proton/Wine children. Only used for
/// non-store launches, which are spawned as their own process group.
fn kill_process_group(pid: u32) {
    if pid == 0 {
        return;
    }
    // SAFETY: kill(2) only reads the integer arguments; the negative pid targets
    // the process group created by `LaunchPlan::spawn` and does not touch memory.
    let result = unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
    if result != 0 {
        tracing::warn!(
            "could not terminate launch group {pid}: {}",
            std::io::Error::last_os_error()
        );
    }
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("bigpicture.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
    }
}
