// SPDX-License-Identifier: GPL-3.0-or-later

//! PS5-inspired home screen: a horizontal icon rail, a large contextual hero,
//! the SteamGridDB title logo and the primary Play action.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;

use launcherx_core::artwork::ArtworkPaths;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;

use crate::app::GameStatus;
use crate::gamepad::Direction;

use super::cards::IconCard;
use super::{BigPicture, format_timestamp};

pub(crate) struct Home {
    pub(crate) page: gtk::Box,
    stack: gtk::Stack,
    content: gtk::Box,
    strip: gtk::ScrolledWindow,
    strip_box: gtk::Box,
    cards: RefCell<Vec<Rc<IconCard>>>,
    ids: RefCell<Vec<String>>,
    selected: Cell<usize>,
    built: Cell<bool>,
    dirty: Cell<bool>,

    empty: gtk::Label,
    bottom: gtk::Box,
    logo_clamp: adw::Clamp,
    logo_picture: gtk::Picture,
    logo_path: RefCell<Option<std::path::PathBuf>>,
    title: gtk::Label,
    meta: gtk::Label,
    status: gtk::Label,
    play: gtk::Button,
    more: gtk::Button,
    info_game: RefCell<Option<String>>,
    fade: RefCell<Option<adw::TimedAnimation>>,
}

impl Home {
    pub(crate) fn new(lang: Lang) -> Self {
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();
        let stack = gtk::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(160)
            .build();
        page.append(&stack);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .spacing(10)
            .build();

        let strip_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_start(4)
            .margin_end(4)
            .margin_top(8)
            .margin_bottom(8)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .css_classes(["bp-icon-rail"])
            .build();
        let strip = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .kinetic_scrolling(true)
            .hexpand(true)
            .vexpand(false)
            .propagate_natural_height(false)
            .child(&strip_box)
            .css_classes(["bp-icon-scroller"])
            .build();
        content.append(&strip);
        let spacer = gtk::Box::builder().vexpand(true).build();
        content.append(&spacer);

        let bottom = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(9)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .margin_start(4)
            .margin_end(24)
            .margin_bottom(8)
            .build();
        let status = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .halign(gtk::Align::Start)
            .visible(false)
            .css_classes(["bp-home-status"])
            .build();
        let logo_picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .halign(gtk::Align::Start)
            .css_classes(["bp-home-logo"])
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
            .halign(gtk::Align::Start)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .lines(2)
            .max_width_chars(30)
            .css_classes(["bp-home-title"])
            .build();
        let meta = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["bp-home-meta"])
            .build();
        let play = gtk::Button::builder()
            .label(i18n::tr(lang, "bp_play"))
            .css_classes(["bp-play-pill"])
            .build();
        let more = gtk::Button::builder()
            .label("…")
            .tooltip_text(i18n::tr(lang, "bp_details"))
            .css_classes(["bp-more-button"])
            .build();
        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .valign(gtk::Align::Center)
            .build();
        actions.append(&play);
        actions.append(&more);
        bottom.append(&status);
        bottom.append(&logo_clamp);
        bottom.append(&title);
        bottom.append(&meta);
        bottom.append(&actions);
        content.append(&bottom);

        let empty = gtk::Label::builder()
            .label(i18n::tr(lang, "bp_empty_library"))
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .wrap(true)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["bp-empty"])
            .build();
        stack.add_named(&content, Some("content"));
        stack.add_named(&empty, Some("empty"));

        let title_ref = title.clone();
        let clamp_ref = logo_clamp.clone();
        logo_picture.connect_paintable_notify(move |picture| {
            let has_logo = picture.paintable().is_some();
            clamp_ref.set_visible(has_logo);
            title_ref.set_visible(!has_logo);
        });

        Self {
            page,
            stack,
            content,
            strip,
            strip_box,
            cards: RefCell::new(Vec::new()),
            ids: RefCell::new(Vec::new()),
            selected: Cell::new(0),
            built: Cell::new(false),
            dirty: Cell::new(true),
            empty,
            bottom,
            logo_clamp,
            logo_picture,
            logo_path: RefCell::new(None),
            title,
            meta,
            status,
            play,
            more,
            info_game: RefCell::new(None),
            fade: RefCell::new(None),
        }
    }

    pub(crate) fn connect(&self, bp: &Rc<BigPicture>) {
        let weak = Rc::downgrade(bp);
        self.play.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade()
                && let Some(id) = bp.home.current_game_id()
            {
                bp.ui.launch_game(&id);
            }
        });
        let weak = Rc::downgrade(bp);
        self.more.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade()
                && let Some(id) = bp.home.current_game_id()
            {
                bp.open_detail(&id);
            }
        });
    }

    pub(crate) fn mark_dirty(&self) {
        self.dirty.set(true);
    }

    pub(crate) fn ensure_built(&self, bp: &Rc<BigPicture>) {
        if !self.built.get() || self.dirty.get() {
            self.rebuild(bp);
        }
    }

    pub(crate) fn rebuild(&self, bp: &Rc<BigPicture>) {
        let previous = self.selected_id();
        let ids = self.home_ids(bp);
        self.built.set(true);
        self.dirty.set(false);

        let old: Vec<Rc<IconCard>> = self.cards.borrow_mut().drain(..).collect();
        for card in old {
            self.strip_box.remove(&card.button);
        }
        let size = bp.size.get();
        self.logo_clamp.set_maximum_size(size.logo_max);
        self.bottom
            .set_margin_bottom((size.margin as f64 * 1.8).round() as i32);
        if ids.is_empty() {
            self.stack.set_visible_child_name("empty");
            self.content.set_visible(false);
            self.empty.set_visible(true);
            self.clear_info();
            bp.clear_background();
            return;
        }

        let mut cards = Vec::with_capacity(ids.len());
        for id in &ids {
            let Some(game) = bp.ui.state.borrow().library.game(id).cloned() else {
                continue;
            };
            let card = IconCard::new(bp);
            card.bind(bp, &game, size.icon_size);
            if let Some(icon) = bp.asset_paths(id).icon {
                card.apply_icon(&icon);
            }
            self.strip_box.append(&card.button);
            cards.push(card);
        }
        if cards.is_empty() {
            self.stack.set_visible_child_name("empty");
            self.content.set_visible(false);
            self.empty.set_visible(true);
            self.clear_info();
            bp.clear_background();
            return;
        }
        self.strip
            .set_height_request(cards.first().map_or(120, |card| card.outer_size() + 18));
        self.stack.set_visible_child_name("content");
        self.content.set_visible(true);
        self.empty.set_visible(false);
        *self.cards.borrow_mut() = cards;
        *self.ids.borrow_mut() = ids;

        let index = previous
            .as_deref()
            .and_then(|id| self.ids.borrow().iter().position(|item| item == id))
            .unwrap_or(0)
            .min(self.cards.borrow().len().saturating_sub(1));
        self.apply_selection(bp, index, false, false);
    }

    fn home_ids(&self, bp: &Rc<BigPicture>) -> Vec<String> {
        let state = bp.ui.state.borrow();
        let count = state.settings.big_picture_recent_count.clamp(4, 24);
        let mut games: Vec<&Game> = state
            .library
            .games()
            .iter()
            .filter(|game| !game.hidden)
            .collect();
        let mut recent: Vec<&Game> = games
            .iter()
            .copied()
            .filter(|game| game.last_played > 0)
            .collect();
        recent.sort_by(|a, b| {
            b.last_played
                .cmp(&a.last_played)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let mut favorites: Vec<&Game> = games
            .iter()
            .copied()
            .filter(|game| game.is_favorite())
            .collect();
        favorites.sort_by_cached_key(|game| game.name.to_lowercase());
        let mut added: Vec<&Game> = std::mem::take(&mut games);
        added.sort_by(|a, b| {
            b.added
                .cmp(&a.added)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        let mut out = Vec::with_capacity(count);
        for game in recent.into_iter().chain(favorites).chain(added) {
            if out.len() >= count {
                break;
            }
            if !out.iter().any(|id: &String| id == &game.id) {
                out.push(game.id.clone());
            }
        }
        out
    }

    pub(crate) fn navigate(&self, bp: &Rc<BigPicture>, direction: Direction) {
        let action_focus = self.play.has_focus() || self.more.has_focus();
        if action_focus {
            match direction {
                Direction::Up => self.focus_selected(bp),
                Direction::Left => {
                    if self.play.is_sensitive() {
                        self.play.grab_focus();
                    } else {
                        self.more.grab_focus();
                    }
                }
                Direction::Right => {
                    self.more.grab_focus();
                }
                Direction::Down => {}
            }
            return;
        }
        let total = self.cards.borrow().len();
        if total == 0 {
            return;
        }
        let index = self.selected.get().min(total - 1);
        match direction {
            Direction::Left if index > 0 => self.apply_selection(bp, index - 1, true, true),
            Direction::Right if index + 1 < total => {
                self.apply_selection(bp, index + 1, true, true)
            }
            Direction::Down => {
                if self.play.is_sensitive() {
                    self.play.grab_focus();
                } else {
                    self.more.grab_focus();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn focus_selected(&self, bp: &Rc<BigPicture>) {
        self.ensure_built(bp);
        let total = self.cards.borrow().len();
        if total == 0 {
            return;
        }
        let index = self.selected.get().min(total - 1);
        self.apply_selection(bp, index, true, false);
        if let Some(card) = self.cards.borrow().get(index) {
            card.button.grab_focus();
            self.scroll_to(index);
        }
    }

    pub(crate) fn selected_id(&self) -> Option<String> {
        self.ids.borrow().get(self.selected.get()).cloned()
    }

    /// The game currently presented in the lower panel. It follows mouse hover,
    /// so clicking Play while previewing another icon starts that game.
    pub(crate) fn current_game_id(&self) -> Option<String> {
        self.info_game
            .borrow()
            .clone()
            .or_else(|| self.selected_id())
    }

    pub(crate) fn set_selected_by_id(&self, bp: &Rc<BigPicture>, game_id: &str) {
        if self.selected_id().as_deref() == Some(game_id) {
            return;
        }
        if let Some(index) = self.ids.borrow().iter().position(|id| id == game_id) {
            self.apply_selection(bp, index, false, false);
        }
    }

    fn apply_selection(&self, bp: &Rc<BigPicture>, index: usize, focus: bool, animate: bool) {
        let total = self.cards.borrow().len();
        if total == 0 {
            return;
        }
        let index = index.min(total - 1);
        let previous = self.selected.get();
        if previous != index
            && let Some(card) = self.cards.borrow().get(previous)
        {
            card.set_selected(false, animate && !bp.reduce_motion());
        }
        self.selected.set(index);
        let Some(id) = self.ids.borrow().get(index).cloned() else {
            return;
        };
        if let Some(card) = self.cards.borrow().get(index) {
            card.set_selected(true, animate && !bp.reduce_motion());
            if focus {
                card.button.grab_focus();
                self.scroll_to(index);
            }
        }
        self.show_info(bp, &id);
        if bp.screen.get() == super::Screen::Home {
            bp.preview_game(&id);
            bp.ensure_artwork(&id);
        }
    }

    fn scroll_to(&self, index: usize) {
        let Some(card) = self.cards.borrow().get(index).cloned() else {
            return;
        };
        let Some(bounds) = card.button.compute_bounds(&self.strip_box) else {
            return;
        };
        let adjustment = self.strip.hadjustment();
        let left = adjustment.value();
        let width = self.strip.width().max(1) as f64;
        let right = left + width;
        let x = bounds.x() as f64;
        let card_w = bounds.width() as f64;
        if x < left {
            adjustment.set_value((x - 14.0).max(adjustment.lower()));
        } else if x + card_w > right {
            adjustment.set_value(
                (x + card_w - width + 14.0).min(adjustment.upper() - adjustment.page_size()),
            );
        }
    }

    pub(crate) fn show_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        self.show_info_inner(bp, game_id, true);
    }

    pub(crate) fn preview_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        self.show_info_inner(bp, game_id, false);
    }

    fn show_info_inner(&self, bp: &Rc<BigPicture>, game_id: &str, animate: bool) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        let same = self.info_game.borrow().as_deref() == Some(game_id);
        *self.info_game.borrow_mut() = Some(game_id.to_string());
        self.title.set_label(&game.name);
        let last = if game.last_played > 0 {
            format_timestamp(game.last_played, bp.lang())
                .map(|date| format!("{}: {date}", i18n::tr(bp.lang(), "bp_last_played")))
                .unwrap_or_default()
        } else {
            i18n::tr(bp.lang(), "bp_never_played").to_string()
        };
        let platform = if game.is_windows() {
            "Windows"
        } else {
            "Linux"
        };
        self.meta.set_label(&format!(
            "{}  ·  {platform}  ·  {last}",
            game.source.label()
        ));
        self.update_status_visuals(bp, &game);
        let paths = bp.asset_paths(game_id);
        self.set_logo(paths.logo.as_deref());
        self.more.set_sensitive(true);

        if same || !animate || bp.reduce_motion() {
            self.bottom.set_opacity(1.0);
            return;
        }
        self.fade.borrow_mut().take();
        self.bottom.set_opacity(0.0);
        let weak = self.bottom.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(bottom) = weak.upgrade() {
                bottom.set_opacity(value);
            }
        });
        let animation = adw::TimedAnimation::new(&self.bottom, 0.0, 1.0, 200, target);
        animation.play();
        *self.fade.borrow_mut() = Some(animation);
    }

    fn set_logo(&self, path: Option<&Path>) {
        let same = match (self.logo_path.borrow().as_deref(), path) {
            (Some(current), Some(next)) => current == next,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        *self.logo_path.borrow_mut() = path.map(Path::to_path_buf);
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

    fn update_status_visuals(&self, bp: &Rc<BigPicture>, game: &Game) {
        let lang = bp.lang();
        let status = bp.ui.game_status(&game.id);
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
    }

    pub(crate) fn update_statuses(&self, bp: &Rc<BigPicture>) {
        if let Some(id) = self.info_game.borrow().clone()
            && let Some(game) = bp.ui.state.borrow().library.game(&id)
        {
            self.update_status_visuals(bp, game);
        }
    }

    pub(crate) fn apply_artwork(&self, bp: &Rc<BigPicture>, game_id: &str, paths: &ArtworkPaths) {
        for card in self.cards.borrow().iter() {
            if card.game_id().as_deref() == Some(game_id)
                && let Some(icon) = paths.icon.as_deref()
            {
                card.apply_icon(icon);
            }
        }
        if self.info_game.borrow().as_deref() == Some(game_id) {
            self.set_logo(paths.logo.as_deref());
        }
        let _ = bp;
    }

    pub(crate) fn apply_thumbnail(&self, game_id: &str, generation: u64, path: Option<&Path>) {
        let Some(path) = path else {
            return;
        };
        for card in self.cards.borrow().iter() {
            if card.game_id().as_deref() == Some(game_id) && card.generation() == generation {
                card.apply_thumbnail(path);
            }
        }
    }

    pub(crate) fn refresh_game(&self, bp: &Rc<BigPicture>, game_id: &str) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        let size = bp.size.get();
        for card in self.cards.borrow().iter() {
            if card.game_id().as_deref() == Some(game_id) {
                card.reload(bp, &game, size.icon_size);
                if let Some(icon) = bp.asset_paths(game_id).icon {
                    card.apply_icon(&icon);
                }
            }
        }
        if self.info_game.borrow().as_deref() == Some(game_id) {
            self.show_info_inner(bp, game_id, false);
        }
    }

    fn clear_info(&self) {
        *self.info_game.borrow_mut() = None;
        self.title.set_label("");
        self.meta.set_label("");
        self.status.set_visible(false);
        self.logo_picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.logo_picture.set_file(None::<&gio::File>);
        self.logo_clamp.set_visible(false);
        self.title.set_visible(true);
        *self.logo_path.borrow_mut() = None;
    }
}
