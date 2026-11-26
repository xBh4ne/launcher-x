// SPDX-License-Identifier: GPL-3.0-or-later

//! Cinematic game detail screen with a single dominant action.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use launcherx_core::artwork::ArtworkPaths;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;
use launcherx_core::settings::CoverType;

use crate::app::GameStatus;
use crate::gamepad::Direction;

use super::{BigPicture, BpSize, format_timestamp};

pub(crate) struct Detail {
    pub(crate) page: gtk::Box,
    title: gtk::Label,
    meta: gtk::Label,
    status: gtk::Label,
    last: gtk::Label,
    added: gtk::Label,
    source_badge: gtk::Label,
    platform_badge: gtk::Label,
    fix_badge: gtk::Label,
    logo_clamp: adw::Clamp,
    logo_picture: gtk::Picture,
    logo_path: RefCell<Option<std::path::PathBuf>>,
    cover_view: gtk::ScrolledWindow,
    cover_slot: gtk::Fixed,
    cover: gtk::Picture,
    cover_placeholder: gtk::Box,
    play: gtk::Button,
    favorite: gtk::Button,
    edit: gtk::Button,
    cover_button: gtk::Button,
    folder: gtk::Button,
    actions: Vec<gtk::Button>,
    action_index: Rc<Cell<usize>>,
    game_id: RefCell<Option<String>>,
    cover_w: Cell<i32>,
    cover_h: Cell<i32>,
}

impl Detail {
    pub(crate) fn new(lang: Lang) -> Self {
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(48)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .vexpand(true)
            .build();

        let left = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        let status = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .halign(gtk::Align::Start)
            .visible(false)
            .css_classes(["bp-detail-status"])
            .build();
        let badges = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let source_badge = badge();
        let platform_badge = badge();
        let fix_badge = badge();
        fix_badge.add_css_class("bp-badge-fixed");
        badges.append(&source_badge);
        badges.append(&platform_badge);
        badges.append(&fix_badge);

        let logo_picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .halign(gtk::Align::Start)
            .css_classes(["bp-detail-logo"])
            .build();
        let logo_clamp = adw::Clamp::builder()
            .child(&logo_picture)
            .maximum_size(560)
            .halign(gtk::Align::Start)
            .visible(false)
            .build();
        logo_clamp.set_unit(adw::LengthUnit::Px);
        let title = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .lines(2)
            .css_classes(["bp-detail-title"])
            .build();
        let title_ref = title.clone();
        let clamp_ref = logo_clamp.clone();
        logo_picture.connect_paintable_notify(move |picture| {
            let has_logo = picture.paintable().is_some();
            clamp_ref.set_visible(has_logo);
            title_ref.set_visible(!has_logo);
        });
        let meta = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["bp-detail-meta"])
            .build();
        let last = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .css_classes(["bp-detail-meta"])
            .build();
        let added = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .css_classes(["bp-detail-meta"])
            .build();

        let play = gtk::Button::builder()
            .label(i18n::tr(lang, "bp_play"))
            .halign(gtk::Align::Start)
            .css_classes(["bp-play-pill"])
            .build();
        let secondary = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(6)
            .build();
        let favorite = gtk::Button::builder()
            .label(i18n::tr(lang, "bp_favorite"))
            .css_classes(["bp-secondary-button"])
            .build();
        let edit = secondary_button(i18n::tr(lang, "edit_game"), "document-edit-symbolic");
        let cover_button = secondary_button(i18n::tr(lang, "cover"), "folder-pictures-symbolic");
        let folder = secondary_button(i18n::tr(lang, "open_game_folder"), "folder-open-symbolic");
        secondary.append(&favorite);
        secondary.append(&edit);
        secondary.append(&cover_button);
        secondary.append(&folder);

        left.append(&status);
        left.append(&badges);
        left.append(&logo_clamp);
        left.append(&title);
        left.append(&meta);
        left.append(&last);
        left.append(&added);
        left.append(&play);
        left.append(&secondary);

        let cover = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-detail-cover"])
            .build();
        let cover_placeholder = gtk::Box::builder()
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-cover-placeholder"])
            .build();
        let placeholder_icon = gtk::Image::builder()
            .icon_name("input-gaming-symbolic")
            .pixel_size(64)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .build();
        cover_placeholder.append(&placeholder_icon);
        // Fixed gives the cover an exact cinematic size; GtkPicture alone
        // would grow to the full resolution of the source artwork.
        let cover_slot = gtk::Fixed::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["bp-detail-cover-slot"])
            .build();
        cover_slot.put(&cover, 0.0, 0.0);
        cover_slot.put(&cover_placeholder, 0.0, 0.0);
        let placeholder_ref = cover_placeholder.clone();
        cover.connect_paintable_notify(move |picture| {
            placeholder_ref.set_visible(picture.paintable().is_none());
        });
        // A plain Fixed measures its children's natural size: a 600x900 cover
        // would enlarge the slot and leave a dark strip below the artwork.
        // The scroller reports only the requested viewport and clips the rest.
        let cover_view = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(false)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .child(&cover_slot)
            .css_classes(["bp-detail-cover-view"])
            .build();

        page.append(&left);
        page.append(&cover_view);
        let actions = vec![
            play.clone(),
            favorite.clone(),
            edit.clone(),
            cover_button.clone(),
            folder.clone(),
        ];

        Self {
            page,
            title,
            meta,
            status,
            last,
            added,
            source_badge,
            platform_badge,
            fix_badge,
            logo_clamp,
            logo_picture,
            logo_path: RefCell::new(None),
            cover_view,
            cover_slot,
            cover,
            cover_placeholder,
            play,
            favorite,
            edit,
            cover_button,
            folder,
            actions,
            action_index: Rc::new(Cell::new(0)),
            game_id: RefCell::new(None),
            cover_w: Cell::new(340),
            cover_h: Cell::new(510),
        }
    }

    pub(crate) fn connect(&self, bp: &Rc<BigPicture>) {
        let weak = Rc::downgrade(bp);
        self.play.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade()
                && let Some(id) = bp.detail.current_id()
            {
                bp.ui.launch_game(&id);
                bp.detail.update_status(&bp);
            }
        });
        let weak = Rc::downgrade(bp);
        self.favorite.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.toggle_favorite_for_detail();
            }
        });
        let weak = Rc::downgrade(bp);
        self.edit.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade()
                && let Some(id) = bp.detail.current_id()
            {
                crate::dialogs::open_editor(bp.ui.clone(), &id);
            }
        });
        let weak = Rc::downgrade(bp);
        self.cover_button.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade()
                && let Some(id) = bp.detail.current_id()
            {
                let kind = match bp.ui.state.borrow().settings.cover_type {
                    CoverType::Static => launcherx_core::sgdb::GridType::Static,
                    CoverType::Animated => launcherx_core::sgdb::GridType::Animated,
                };
                crate::dialogs::open_cover_picker(bp.ui.clone(), &id, kind, &bp.ui.window, None);
            }
        });
        let weak = Rc::downgrade(bp);
        self.folder.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade()
                && let Some(id) = bp.detail.current_id()
            {
                let location = bp
                    .ui
                    .state
                    .borrow()
                    .library
                    .game(&id)
                    .and_then(Game::location);
                if let Some(location) = location {
                    let _ = gio::AppInfo::launch_default_for_uri(
                        &gio::File::for_path(&location).uri(),
                        gio::AppLaunchContext::NONE,
                    );
                }
            }
        });
    }

    pub(crate) fn current_id(&self) -> Option<String> {
        self.game_id.borrow().clone()
    }

    pub(crate) fn show(&self, bp: &Rc<BigPicture>, game_id: &str) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        *self.game_id.borrow_mut() = Some(game_id.to_string());
        self.populate(bp, &game);
        self.set_cover(bp, &game);
        self.update_status(bp);
        self.update_cover_size(bp, bp.size.get());
        self.action_index.set(0);
        self.play.grab_focus();
        bp.preview_game(game_id);
    }

    fn populate(&self, bp: &Rc<BigPicture>, game: &Game) {
        let lang = bp.lang();
        self.title.set_label(&game.name);
        self.set_logo(bp.asset_paths(&game.id).logo.as_deref());
        self.source_badge.set_label(game.source.label());
        self.platform_badge.set_label(if game.is_windows() {
            "Windows"
        } else {
            "Linux"
        });
        self.fix_badge.set_visible(game.online_fix);
        self.fix_badge.set_label(i18n::tr(lang, "online_fix"));
        let mut meta = vec![game.launch_mode.label().to_string()];
        if game.is_favorite() {
            meta.push(i18n::tr(lang, "bp_favorites").to_string());
        }
        self.meta.set_label(&meta.join("  ·  "));
        self.last
            .set_label(&match format_timestamp(game.last_played, lang) {
                Some(date) => format!("{}: {date}", i18n::tr(lang, "bp_last_played")),
                None => i18n::tr(lang, "bp_never_played").to_string(),
            });
        self.added.set_label(&format!(
            "{}: {}",
            i18n::tr(lang, "bp_added"),
            format_timestamp(game.added, lang).unwrap_or_default()
        ));
        let favorite_label = if game.is_favorite() {
            i18n::tr(lang, "bp_unfavorite")
        } else {
            i18n::tr(lang, "bp_favorite")
        };
        self.favorite.set_label(favorite_label);
        self.folder.set_sensitive(game.location().is_some());
    }

    fn set_cover(&self, bp: &Rc<BigPicture>, game: &Game) {
        self.cover.set_paintable(None::<&gtk::gdk::Texture>);
        self.cover.set_file(None::<&gio::File>);
        self.cover_placeholder.set_visible(true);
        if let Some(path) = bp.ui.cover_path_for_game(game, false) {
            self.cover_view.set_visible(true);
            self.cover.set_file(Some(&gio::File::for_path(&path)));
        } else {
            // Without a portrait cover the large empty card is just noise; the
            // hero and logo already identify the game.
            self.cover_view.set_visible(false);
        }
    }

    fn update_cover_size(&self, _bp: &Rc<BigPicture>, size: BpSize) {
        let width = (size.home_w as f64 * 1.9).clamp(240.0, 760.0) as i32;
        let height = (width as f64 * 1.5).round() as i32;
        if width == self.cover_w.get() && height == self.cover_h.get() {
            return;
        }
        self.cover_w.set(width);
        self.cover_h.set(height);
        self.cover_view.set_size_request(width, height);
        self.cover_slot.set_size_request(width, height);
        self.cover.set_size_request(width, height);
        self.cover_placeholder.set_size_request(width, height);
    }

    pub(crate) fn apply_artwork(&self, bp: &Rc<BigPicture>, game_id: &str, paths: &ArtworkPaths) {
        if self.current_id().as_deref() == Some(game_id) {
            self.set_logo(paths.logo.as_deref());
        }
        let _ = bp;
    }

    fn set_logo(&self, path: Option<&std::path::Path>) {
        let same = match (self.logo_path.borrow().as_deref(), path) {
            (Some(current), Some(next)) => current == next,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        *self.logo_path.borrow_mut() = path.map(std::path::Path::to_path_buf);
        self.logo_picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.logo_picture.set_file(None::<&gio::File>);
        match path {
            Some(path) if path.is_file() => {
                self.logo_picture.set_file(Some(&gio::File::for_path(path)));
            }
            _ => {
                self.logo_clamp.set_visible(false);
                self.title.set_visible(true);
            }
        }
    }

    pub(crate) fn refresh(&self, bp: &Rc<BigPicture>) {
        let Some(id) = self.current_id() else {
            return;
        };
        let Some(game) = bp.ui.state.borrow().library.game(&id).cloned() else {
            self.clear();
            return;
        };
        self.populate(bp, &game);
        self.set_cover(bp, &game);
        self.update_status(bp);
    }

    pub(crate) fn layout_changed(&self, bp: &Rc<BigPicture>) {
        self.update_cover_size(bp, bp.size.get());
    }

    /// Returns `false` when the game disappeared from the library.
    pub(crate) fn update_status(&self, bp: &Rc<BigPicture>) -> bool {
        let Some(id) = self.current_id() else {
            return false;
        };
        let Some(game) = bp.ui.state.borrow().library.game(&id).cloned() else {
            self.clear();
            return false;
        };
        let lang = bp.lang();
        let status = bp.ui.game_status(&id);
        for class in [
            "bp-status-idle",
            "bp-status-launching",
            "bp-status-running",
            "bp-status-stopping",
            "bp-status-error",
        ] {
            self.status.remove_css_class(class);
        }
        let (text, class, play_label, sensitive) = match status {
            GameStatus::Idle => (
                i18n::tr(lang, "bp_status_idle"),
                "bp-status-idle",
                i18n::tr(lang, "bp_play"),
                true,
            ),
            GameStatus::Launching => (
                i18n::tr(lang, "bp_status_launching"),
                "bp-status-launching",
                i18n::tr(lang, "bp_launching"),
                false,
            ),
            GameStatus::Running => (
                i18n::tr(lang, "bp_status_running"),
                "bp-status-running",
                i18n::tr(lang, "bp_running"),
                false,
            ),
            GameStatus::Stopping => (
                i18n::tr(lang, "bp_status_stopping"),
                "bp-status-stopping",
                i18n::tr(lang, "bp_stopping"),
                false,
            ),
            GameStatus::Error => (
                i18n::tr(lang, "bp_status_error"),
                "bp-status-error",
                i18n::tr(lang, "bp_play"),
                true,
            ),
        };
        self.status.add_css_class(class);
        self.status.set_label(text);
        self.status.set_visible(status != GameStatus::Idle);
        self.play.set_label(play_label);
        self.play.set_sensitive(sensitive);
        if status == GameStatus::Idle {
            self.last
                .set_label(&match format_timestamp(game.last_played, lang) {
                    Some(date) => format!("{}: {date}", i18n::tr(lang, "bp_last_played")),
                    None => i18n::tr(lang, "bp_never_played").to_string(),
                });
        }
        true
    }

    pub(crate) fn navigate(&self, _bp: &Rc<BigPicture>, direction: Direction) {
        if self.actions.is_empty() {
            return;
        }
        let current = self
            .action_index
            .get()
            .min(self.actions.len().saturating_sub(1));
        let next = match direction {
            Direction::Up | Direction::Left => current.saturating_sub(1),
            Direction::Down | Direction::Right => (current + 1).min(self.actions.len() - 1),
        };
        self.action_index.set(next);
        self.actions[next].grab_focus();
    }

    pub(crate) fn activate_focused(&self, bp: &Rc<BigPicture>) {
        if let Some(focus) = gtk::prelude::RootExt::focus(&bp.ui.window) {
            if focus.activate() {
                return;
            }
            // A disabled action must not fall back to the play button: that
            // would restart a running game from the detail screen.
            if focus.is::<gtk::Button>() {
                return;
            }
        }
        if self.play.is_sensitive() {
            self.play.emit_clicked();
        }
    }

    fn clear(&self) {
        self.game_id.borrow_mut().take();
        self.title.set_label("");
        self.meta.set_label("");
        self.last.set_label("");
        self.added.set_label("");
        self.status.set_visible(false);
        self.cover.set_paintable(None::<&gtk::gdk::Texture>);
        self.cover.set_file(None::<&gio::File>);
        self.cover_placeholder.set_visible(true);
        self.cover_view.set_visible(false);
        self.logo_picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.logo_picture.set_file(None::<&gio::File>);
        self.logo_clamp.set_visible(false);
        self.title.set_visible(true);
        *self.logo_path.borrow_mut() = None;
    }
}

fn secondary_button(label: &str, icon: &str) -> gtk::Button {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(7)
        .build();
    let image = gtk::Image::builder().icon_name(icon).pixel_size(16).build();
    let text = gtk::Label::builder().label(label).build();
    content.append(&image);
    content.append(&text);
    gtk::Button::builder()
        .child(&content)
        .css_classes(["bp-secondary-button"])
        .build()
}

fn badge() -> gtk::Label {
    gtk::Label::builder()
        .label("")
        .xalign(0.0)
        .css_classes(["bp-badge"])
        .build()
}
