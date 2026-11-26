// SPDX-License-Identifier: GPL-3.0-or-later

//! Cinematic game detail screen with a single dominant action.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::AnimationExt;
use gtk::prelude::*;

use launcherx_core::artwork::ArtworkPaths;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;
use launcherx_core::settings::CoverType;

use crate::gamepad::Direction;

use super::layers::stop_animation;
use super::logo::LogoView;
use super::status;
use super::{BigPicture, BpSize, format_timestamp};

pub(crate) struct Detail {
    pub(crate) page: gtk::Box,
    left: gtk::Box,
    title: gtk::Label,
    meta: gtk::Label,
    status: gtk::Label,
    status_visible: Cell<bool>,
    status_fade: RefCell<Option<adw::TimedAnimation>>,
    last: gtk::Label,
    added: gtk::Label,
    source_badge: gtk::Label,
    platform_badge: gtk::Label,
    fix_badge: gtk::Label,
    logo: Rc<LogoView>,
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
    enter_fade: RefCell<Option<adw::TimedAnimation>>,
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
            // The focus outline and the pill shadow must be allowed to paint
            // into the page margin instead of being clipped at the content edge.
            .overflow(gtk::Overflow::Visible)
            .build();

        let left = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .overflow(gtk::Overflow::Visible)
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

        let title = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .lines(2)
            .css_classes(["bp-detail-title"])
            .build();
        let logo = LogoView::new(&title, "bp-detail-logo");
        let logo_clamp = logo.clamp.clone();
        // A clear breathing space between the logo/fallback title and the
        // metadata block: 12 px column spacing + this 30 px margin = 42 px.
        let meta = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_top(30)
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
            left,
            title,
            meta,
            status,
            status_visible: Cell::new(false),
            status_fade: RefCell::new(None),
            last,
            added,
            source_badge,
            platform_badge,
            fix_badge,
            logo,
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
            enter_fade: RefCell::new(None),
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
        self.update_layout(bp.size.get());
        *self.game_id.borrow_mut() = Some(game_id.to_string());
        self.populate(bp, &game);
        self.set_cover(bp, &game);
        self.update_status(bp);
        self.update_cover_size(bp, bp.size.get());
        self.action_index.set(0);
        self.play.grab_focus();
        bp.preview_game(game_id);
    }

    /// A short, soft entrance so opening a game reads as a transition instead
    /// of a page swap. The stack already slides; this only lifts the content.
    pub(crate) fn animate_enter(&self, bp: &Rc<BigPicture>) {
        stop_animation(&self.enter_fade);
        if bp.reduce_motion() || !self.left.is_mapped() {
            self.left.set_opacity(1.0);
            self.cover_view.set_opacity(1.0);
            return;
        }
        self.left.set_opacity(0.0);
        self.cover_view.set_opacity(0.0);
        let left = self.left.clone();
        let cover = self.cover_view.clone();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            left.set_opacity(value);
            cover.set_opacity(value);
        });
        let animation = adw::TimedAnimation::new(&self.left, 0.0, 1.0, 260, target);
        animation.play();
        *self.enter_fade.borrow_mut() = Some(animation);
    }

    fn populate(&self, bp: &Rc<BigPicture>, game: &Game) {
        let lang = bp.lang();
        self.title.set_label(&game.name);
        self.logo
            .set_logo(bp.asset_paths(&game.id).logo.as_deref(), bp.reduce_motion());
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
            self.logo
                .set_logo(paths.logo.as_deref(), bp.reduce_motion());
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
        self.update_layout(bp.size.get());
        self.update_cover_size(bp, bp.size.get());
    }

    fn update_layout(&self, size: BpSize) {
        self.update_logo_bounds(size);
        // One consistent gutter for badges, logo, metadata, GIOCA and the
        // secondary row. It also gives outlines/shadows room at the left edge.
        let inset = ((size.margin as f64 * 0.28).round() as i32).max(16);
        self.left.set_margin_start(inset);
    }

    fn update_logo_bounds(&self, size: BpSize) {
        // ~8% larger than the previous detail budget; the home logo budget is
        // already proportional to the viewport, so the aspect ratio is kept.
        let max_w = (size.logo_max as f64 * 1.19).round() as i32;
        let max_h = (size.logo_height as f64 * 1.40).round() as i32;
        self.logo.set_bounds(max_w, max_h);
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
        let current = bp.ui.game_status(&id);
        let visual = status::visual(lang, current);
        for class in status::CLASSES {
            self.status.remove_css_class(class);
        }
        self.status.add_css_class(visual.class);
        self.status.set_label(visual.text);
        let visible = !visual.idle;
        let was_visible = self.status_visible.replace(visible);
        self.status.set_visible(visible);
        if !visible {
            stop_animation(&self.status_fade);
            self.status.set_opacity(1.0);
        } else if !was_visible && !bp.reduce_motion() && self.status.is_mapped() {
            stop_animation(&self.status_fade);
            self.status.set_opacity(0.0);
            let status = self.status.clone();
            let target = adw::CallbackAnimationTarget::new(move |value| status.set_opacity(value));
            let animation = adw::TimedAnimation::new(&self.status, 0.0, 1.0, 180, target);
            animation.play();
            *self.status_fade.borrow_mut() = Some(animation);
        }
        self.play.set_label(visual.play_label);
        self.play.set_sensitive(visual.play_enabled);
        if visual.idle {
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
        self.status_visible.set(false);
        stop_animation(&self.status_fade);
        self.status.set_opacity(1.0);
        self.cover.set_paintable(None::<&gtk::gdk::Texture>);
        self.cover.set_file(None::<&gio::File>);
        self.cover_placeholder.set_visible(true);
        self.cover_view.set_visible(false);
        self.logo.set_logo(None, true);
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
