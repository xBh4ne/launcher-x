// SPDX-License-Identifier: GPL-3.0-or-later

//! Home screen: horizontally scrolling rows plus the contextual game panel.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;

use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;

use crate::app::GameStatus;
use crate::gamepad::Direction;

use super::cards::{Card, CardKind};
use super::{BigPicture, format_timestamp};

struct HomeRow {
    root: gtk::Box,
    scroller: gtk::ScrolledWindow,
    card_row: gtk::Box,
    ids: Vec<String>,
    cards: Vec<Rc<Card>>,
}

pub(crate) struct Home {
    pub(crate) page: gtk::Box,
    rows_box: gtk::Box,
    empty: gtk::Label,
    info: gtk::Box,
    info_title: gtk::Label,
    info_meta: gtk::Label,
    info_status: gtk::Label,
    info_last: gtk::Label,
    rows: RefCell<Vec<HomeRow>>,
    selected_row: Cell<usize>,
    selected_col: Cell<usize>,
    built: Cell<bool>,
    dirty: Cell<bool>,
    info_game: RefCell<Option<String>>,
    info_fade: RefCell<Option<adw::TimedAnimation>>,
}

impl Home {
    pub(crate) fn new(lang: Lang) -> Self {
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .build();

        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(4)
            .margin_bottom(12)
            .css_classes(["bp-home-rows"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .hexpand(true)
            .vexpand(true)
            .child(&rows_box)
            .css_classes(["bp-home-scroller"])
            .build();

        let empty = gtk::Label::builder()
            .label(i18n::tr(lang, "bp_empty_library"))
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .wrap(true)
            .vexpand(true)
            .css_classes(["bp-empty"])
            .build();
        empty.set_visible(false);
        rows_box.append(&empty);

        let info = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .css_classes(["bp-info"])
            .build();
        let info_status = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .visible(false)
            .css_classes(["bp-badge", "bp-badge-accent"])
            .build();
        let info_title = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .lines(1)
            .css_classes(["bp-info-title"])
            .build();
        let info_meta = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["bp-info-meta"])
            .build();
        let info_last = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["bp-info-meta"])
            .build();
        info.append(&info_status);
        info.append(&info_title);
        info.append(&info_meta);
        info.append(&info_last);

        page.append(&scroller);
        page.append(&info);

        Self {
            page,
            rows_box,
            empty,
            info,
            info_title,
            info_meta,
            info_status,
            info_last,
            rows: RefCell::new(Vec::new()),
            selected_row: Cell::new(0),
            selected_col: Cell::new(0),
            built: Cell::new(false),
            dirty: Cell::new(true),
            info_game: RefCell::new(None),
            info_fade: RefCell::new(None),
        }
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
        let (recent, favorites, added) = {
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
            let take = |items: Vec<&Game>| -> Vec<String> {
                items
                    .into_iter()
                    .take(count)
                    .map(|game| game.id.clone())
                    .collect()
            };
            (take(recent), take(favorites), take(added))
        };

        let previous = self.selected_id();
        // Remove the old widgets without holding the rows borrow: unmapping a
        // card emits a motion-leave/focus signal that reads the selection.
        let old_rows: Vec<HomeRow> = self.rows.borrow_mut().drain(..).collect();
        for row in old_rows {
            self.rows_box.remove(&row.root);
        }
        self.built.set(true);
        self.dirty.set(false);

        let rows = [
            ("bp_recent", recent),
            ("bp_favorite_games", favorites),
            ("bp_recently_added", added),
        ];
        let mut built_rows = Vec::new();
        for (title, ids) in rows {
            if ids.is_empty() {
                continue;
            }
            built_rows.push(self.build_row(bp, i18n::tr(bp.lang(), title), ids));
        }
        let has_rows = !built_rows.is_empty();
        for row in &built_rows {
            self.rows_box.append(&row.root);
        }
        self.empty.set_visible(!has_rows);
        *self.rows.borrow_mut() = built_rows;

        // Restore the selected game when possible, otherwise start from the
        // first card of the first row.
        if has_rows {
            if let Some(previous) = previous
                && let Some((row, col)) = self.position_of(&previous)
            {
                self.apply_selection(bp, row, col, false);
            } else {
                self.apply_selection(bp, 0, 0, false);
            }
        } else {
            self.selected_row.set(0);
            self.selected_col.set(0);
            self.clear_info();
            bp.clear_background();
        }
    }

    fn build_row(&self, bp: &Rc<BigPicture>, title: &str, ids: Vec<String>) -> HomeRow {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        let label = gtk::Label::builder()
            .label(title.to_uppercase())
            .xalign(0.0)
            .css_classes(["bp-row-title"])
            .build();
        root.append(&label);

        let card_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(6)
            .margin_end(6)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .kinetic_scrolling(true)
            .hexpand(true)
            .child(&card_row)
            .css_classes(["bp-home-scroller"])
            .build();
        root.append(&scroller);

        let size = bp.size.get();
        let mut cards = Vec::with_capacity(ids.len());
        let mut built_ids = Vec::with_capacity(ids.len());
        let mut height = 300;
        for id in ids {
            let Some(game) = bp.ui.state.borrow().library.game(&id).cloned() else {
                continue;
            };
            let card = Card::new(bp, CardKind::Home);
            card.bind(bp, &game, size.home_w, size.home_h);
            height = card.outer_height();
            card_row.append(&card.button);
            cards.push(card);
            built_ids.push(id);
        }
        scroller.set_height_request(height + 6);

        HomeRow {
            root,
            scroller,
            card_row,
            ids: built_ids,
            cards,
        }
    }

    pub(crate) fn navigate(&self, bp: &Rc<BigPicture>, direction: Direction) {
        let rows = self.rows.borrow();
        if rows.is_empty() {
            return;
        }
        let row = self.selected_row.get().min(rows.len() - 1);
        let col = self.selected_col.get();
        let (next_row, next_col) = match direction {
            Direction::Left => (row, col.saturating_sub(1)),
            Direction::Right => (row, (col + 1).min(rows[row].ids.len().saturating_sub(1))),
            Direction::Up => (row.saturating_sub(1), col),
            Direction::Down => ((row + 1).min(rows.len() - 1), col),
        };
        let clamped_col = next_col.min(rows[next_row].ids.len().saturating_sub(1));
        drop(rows);
        self.apply_selection(bp, next_row, clamped_col, true);
    }

    pub(crate) fn focus_selected(&self, bp: &Rc<BigPicture>) {
        self.ensure_built(bp);
        let rows = self.rows.borrow();
        if rows.is_empty() {
            return;
        }
        let row = self.selected_row.get().min(rows.len() - 1);
        let col = self
            .selected_col
            .get()
            .min(rows[row].ids.len().saturating_sub(1));
        drop(rows);
        self.apply_selection(bp, row, col, true);
    }

    pub(crate) fn selected_id(&self) -> Option<String> {
        let rows = self.rows.borrow();
        let row = rows.get(self.selected_row.get())?;
        row.ids.get(self.selected_col.get()).cloned()
    }

    pub(crate) fn set_selected_by_id(&self, bp: &Rc<BigPicture>, game_id: &str) {
        if self.selected_id().as_deref() == Some(game_id) {
            return;
        }
        if let Some((row, col)) = self.position_of(game_id) {
            self.apply_selection(bp, row, col, false);
        }
    }

    fn position_of(&self, game_id: &str) -> Option<(usize, usize)> {
        let rows = self.rows.borrow();
        for (row_index, row) in rows.iter().enumerate() {
            if let Some(col) = row.ids.iter().position(|id| id == game_id) {
                return Some((row_index, col));
            }
        }
        None
    }

    fn apply_selection(&self, bp: &Rc<BigPicture>, row: usize, col: usize, focus: bool) {
        let rows = self.rows.borrow();
        if row >= rows.len() || rows[row].ids.is_empty() {
            return;
        }
        let col = col.min(rows[row].ids.len() - 1);
        let previous = (self.selected_row.get(), self.selected_col.get());
        if previous.0 < rows.len()
            && let Some(card) = rows[previous.0].cards.get(previous.1)
        {
            card.set_selected(false, !bp.reduce_motion());
        }
        self.selected_row.set(row);
        self.selected_col.set(col);
        let Some(card) = rows[row].cards.get(col) else {
            return;
        };
        card.set_selected(true, !bp.reduce_motion());
        let Some(id) = rows[row].ids.get(col).cloned() else {
            return;
        };
        if focus {
            card.button.grab_focus();
            self.scroll_to_card(&rows[row], col);
        }
        drop(rows);
        self.show_info(bp, &id);
        if bp.screen.get() == super::Screen::Home {
            bp.preview_game(&id);
        }
    }

    fn scroll_to_card(&self, row: &HomeRow, col: usize) {
        let Some(card) = row.cards.get(col) else {
            return;
        };
        let Some(bounds) = card.button.compute_bounds(&row.card_row) else {
            return;
        };
        let adjustment = row.scroller.hadjustment();
        let left = adjustment.value();
        let width = row.scroller.width().max(1) as f64;
        let right = left + width;
        let x = bounds.x() as f64;
        let card_w = bounds.width() as f64;
        if x < left {
            adjustment.set_value((x - 18.0).max(adjustment.lower()));
        } else if x + card_w > right {
            adjustment.set_value(
                (x + card_w - width + 18.0).min(adjustment.upper() - adjustment.page_size()),
            );
        }
    }

    pub(crate) fn show_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        self.show_info_inner(bp, game_id, true);
    }

    /// Updates the contextual panel for a mouse hover without the fade that is
    /// reserved for controller/keyboard selection.
    pub(crate) fn preview_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        self.show_info_inner(bp, game_id, false);
    }

    fn show_info_inner(&self, bp: &Rc<BigPicture>, game_id: &str, animate: bool) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        let same = self.info_game.borrow().as_deref() == Some(game_id);
        self.info_title.set_label(&game.name);
        let mut parts = vec![game.source.label().to_string()];
        parts.push(if game.is_windows() {
            "Windows".to_string()
        } else {
            "Linux".to_string()
        });
        if game.online_fix {
            parts.push(i18n::tr(bp.lang(), "online_fix").to_string());
        }
        if game.is_favorite() {
            parts.push(i18n::tr(bp.lang(), "bp_favorites").to_string());
        }
        self.info_meta.set_label(&parts.join("  ·  "));
        self.update_info_status(bp, &game);
        let last = if game.last_played > 0 {
            format_timestamp(game.last_played, bp.lang())
                .map(|date| format!("{}: {date}", i18n::tr(bp.lang(), "bp_last_played")))
                .unwrap_or_default()
        } else {
            i18n::tr(bp.lang(), "bp_never_played").to_string()
        };
        self.info_last.set_label(&last);
        *self.info_game.borrow_mut() = Some(game_id.to_string());
        if same || !animate || bp.reduce_motion() {
            self.info.set_opacity(1.0);
            return;
        }
        self.info_fade.borrow_mut().take();
        self.info.set_opacity(0.0);
        let weak_info = self.info.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(info) = weak_info.upgrade() {
                info.set_opacity(value);
            }
        });
        let animation = adw::TimedAnimation::new(&self.info, 0.0, 1.0, 200, target);
        animation.play();
        *self.info_fade.borrow_mut() = Some(animation);
    }

    fn update_info_status(&self, bp: &Rc<BigPicture>, game: &Game) {
        let status = bp.ui.game_status(&game.id);
        if status == GameStatus::Idle {
            self.info_status.set_visible(false);
            return;
        }
        let key = match status {
            GameStatus::Idle => "bp_status_idle",
            GameStatus::Launching => "bp_status_launching",
            GameStatus::Running => "bp_status_running",
            GameStatus::Stopping => "bp_status_stopping",
            GameStatus::Error => "bp_status_error",
        };
        self.info_status.set_label(i18n::tr(bp.lang(), key));
        self.info_status.remove_css_class("bp-badge-fixed");
        self.info_status.set_visible(true);
    }

    fn clear_info(&self) {
        self.info_title.set_label("");
        self.info_meta.set_label("");
        self.info_last.set_label("");
        self.info_status.set_visible(false);
        *self.info_game.borrow_mut() = None;
    }

    pub(crate) fn update_statuses(&self, bp: &Rc<BigPicture>) {
        let lang = bp.lang();
        let rows = self.rows.borrow();
        for row in rows.iter() {
            for (card, id) in row.cards.iter().zip(row.ids.iter()) {
                card.set_status(lang, bp.ui.game_status(id));
            }
        }
        if let Some(id) = self.info_game.borrow().clone()
            && let Some(game) = bp.ui.state.borrow().library.game(&id)
        {
            self.update_info_status(bp, game);
        }
    }

    pub(crate) fn apply_thumbnail(&self, game_id: &str, generation: u64, path: Option<&Path>) {
        let Some(path) = path else {
            return;
        };
        for row in self.rows.borrow().iter() {
            for card in &row.cards {
                if card.game_id().as_deref() == Some(game_id) && card.generation() == generation {
                    card.apply_thumbnail(path);
                }
            }
        }
    }

    pub(crate) fn refresh_game(&self, bp: &Rc<BigPicture>, game_id: &str) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        let size = bp.size.get();
        let mut touched = false;
        for row in self.rows.borrow().iter() {
            for (index, id) in row.ids.iter().enumerate() {
                if id == game_id
                    && let Some(card) = row.cards.get(index)
                {
                    card.bind(bp, &game, size.home_w, size.home_h);
                    touched = true;
                }
            }
        }
        if touched && self.selected_id().as_deref() == Some(game_id) {
            self.show_info(bp, game_id);
        }
    }
}
