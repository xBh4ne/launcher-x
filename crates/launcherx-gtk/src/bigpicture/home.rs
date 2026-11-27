// SPDX-License-Identifier: GPL-3.0-or-later

//! PS5-inspired home screen: a horizontal icon rail, a large contextual hero,
//! the SteamGridDB title logo and the primary Play action.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;

use launcherx_core::artwork::ArtworkPaths;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;

use crate::gamepad::Direction;

use super::cards::{ICON_FOCUS_SCALE, IconCard};
use super::layers::stop_animation;
use super::logo::LogoView;
use super::status;
use super::{BigPicture, format_timestamp};

/// How many viewports of icons keep their covers decoded around the rail.
const ICON_PREFETCH_VIEWPORTS: f64 = 0.75;
const SCROLL_FRAME: Duration = Duration::from_millis(16);
/// Left edge of the focused card inside the rail viewport. The strip scrolls
/// underneath it, so the selection always sits at the same point on screen.
const RAIL_ANCHOR: f64 = 30.0;
/// `.bp-icon-card` padding (2 px per side in bigpicture.css).
const ICON_CARD_PADDING: f64 = 4.0;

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
    bottom_margin: Cell<i32>,
    logo: Rc<LogoView>,
    title: gtk::Label,
    meta: gtk::Label,
    status: gtk::Label,
    status_visible: Cell<bool>,
    status_fade: RefCell<Option<adw::TimedAnimation>>,
    play: gtk::Button,
    more: gtk::Button,
    info_game: RefCell<Option<String>>,
    pending_info: RefCell<Option<String>>,
    info_transition: Cell<bool>,
    fade: RefCell<Option<adw::TimedAnimation>>,
    fade_token: Cell<u64>,
    scroll_token: Cell<u64>,
    load_source: RefCell<Option<glib::SourceId>>,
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
            // Internal padding so the selected icon's ring and drop shadow
            // have room inside the scrolling viewport (the scroller must keep
            // clipping the covers themselves).
            .margin_start(RAIL_ANCHOR as i32)
            .margin_end(64)
            .margin_top(30)
            .margin_bottom(46)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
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
            .spacing(10)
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
        let title = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .halign(gtk::Align::Start)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .lines(2)
            .max_width_chars(30)
            .margin_bottom(30)
            .css_classes(["bp-home-title"])
            .build();
        let logo = LogoView::new(&title, "bp-home-logo");
        let logo_clamp = logo.clamp.clone();
        // At least 30 px of air below the title image (plus the column
        // spacing) before the secondary information line.
        logo_clamp.set_margin_bottom(30);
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
            .margin_top(16)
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
            bottom_margin: Cell::new(8),
            logo,
            title,
            meta,
            status,
            status_visible: Cell::new(false),
            status_fade: RefCell::new(None),
            play,
            more,
            info_game: RefCell::new(None),
            pending_info: RefCell::new(None),
            info_transition: Cell::new(false),
            fade: RefCell::new(None),
            fade_token: Cell::new(0),
            scroll_token: Cell::new(0),
            load_source: RefCell::new(None),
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

        // Scrolling the rail is when offscreen icons enter the prefetch window.
        let weak = Rc::downgrade(bp);
        self.strip.hadjustment().connect_value_changed(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.home.schedule_load_visible(&bp);
            }
        });
        let weak = Rc::downgrade(bp);
        self.strip.connect_map(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.home.update_end_margin(&bp);
                bp.home.repin(&bp);
                bp.home.schedule_load_visible(&bp);
            }
        });
        // The viewport width (and therefore the prefetch window and the scroll
        // range) is only known after allocation; recompute both when it
        // settles.
        let weak = Rc::downgrade(bp);
        self.strip.connect_notify_local(Some("width"), move |_, _| {
            if let Some(bp) = weak.upgrade() {
                bp.home.update_end_margin(&bp);
                bp.home.repin(&bp);
                bp.home.schedule_load_visible(&bp);
            }
        });
        let weak = Rc::downgrade(bp);
        self.strip.hadjustment().connect_changed(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.home.schedule_load_visible(&bp);
            }
        });
        // A mouse wheel over the horizontal rail moves the selection, so the
        // fixed cursor and the scrolling strip behave like the D-pad even for
        // mouse users.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(bp);
        let wheel_accumulator = Rc::new(Cell::new(0.0f64));
        wheel.connect_scroll(move |_, _dx, dy| {
            let Some(bp) = weak.upgrade() else {
                return glib::Propagation::Stop;
            };
            wheel_accumulator.set(wheel_accumulator.get() + dy);
            while wheel_accumulator.get().abs() >= 1.0 {
                let direction = if wheel_accumulator.get() > 0.0 {
                    Direction::Right
                } else {
                    Direction::Left
                };
                wheel_accumulator.set(wheel_accumulator.get() - wheel_accumulator.get().signum());
                bp.home.navigate(&bp, direction);
            }
            glib::Propagation::Stop
        });
        self.strip.add_controller(wheel);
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

        let old: Vec<Rc<IconCard>> = std::mem::take(&mut *self.cards.borrow_mut());
        let mut reusable: HashMap<String, Rc<IconCard>> = HashMap::new();
        for card in old {
            if let Some(id) = card.game_id()
                && !reusable.contains_key(&id)
            {
                reusable.insert(id, card);
                continue;
            }
            self.strip_box.remove(&card.button);
        }
        let size = bp.size.get();
        self.logo.set_bounds(size.logo_max, size.logo_height);
        self.bottom_margin
            .set((size.margin as f64 * 1.8).round() as i32);
        self.bottom.set_margin_bottom(self.bottom_margin.get());
        if ids.is_empty() {
            for card in reusable.into_values() {
                self.strip_box.remove(&card.button);
            }
            self.ids.borrow_mut().clear();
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
            let card = reusable.remove(id).unwrap_or_else(|| IconCard::new(bp));
            card.prepare(bp, &game, size.icon_size);
            if let Some(icon) = bp.asset_paths(id).icon {
                card.set_asset_icon(&icon);
            }
            // Reinsert in the new order (recently played games move first)
            // without destroying the widget or decoding its cover again.
            if card.button.parent().is_some() {
                self.strip_box.remove(&card.button);
            }
            self.strip_box.append(&card.button);
            cards.push(card);
        }
        for card in reusable.into_values() {
            self.strip_box.remove(&card.button);
        }
        if cards.is_empty() {
            self.ids.borrow_mut().clear();
            self.stack.set_visible_child_name("empty");
            self.content.set_visible(false);
            self.empty.set_visible(true);
            self.clear_info();
            bp.clear_background();
            return;
        }
        // The row is modular horizontally, but the rail always reserves the
        // focused 2x height vertically so enlarging a square never clips it.
        let focus_size = (size.icon_size as f64 * ICON_FOCUS_SCALE).round() as i32;
        self.strip.set_height_request(focus_size + 76);
        self.update_end_margin(bp);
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
        self.schedule_load_visible(bp);
    }

    fn home_ids(&self, bp: &Rc<BigPicture>) -> Vec<String> {
        let state = bp.ui.state.borrow();
        let mut games: Vec<&Game> = state
            .library
            .games()
            .iter()
            .filter(|game| !game.hidden)
            .collect();
        // The Home rail is the unfiltered library: every visible game appears,
        // and the most recently played ones move to the front automatically
        // after each launch.
        games.sort_by(|a, b| {
            (b.last_played > 0)
                .cmp(&(a.last_played > 0))
                .then_with(|| b.last_played.cmp(&a.last_played))
                .then_with(|| b.is_favorite().cmp(&a.is_favorite()))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        games.into_iter().map(|game| game.id.clone()).collect()
    }

    /// Maps the horizontal viewport to card indices. All cards exist as cheap
    /// widgets so the rail can show the whole library, but only the ones near
    /// the viewport ask the thumbnail pool for a cover.
    fn schedule_load_visible(&self, bp: &Rc<BigPicture>) {
        if self.load_source.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(bp);
        let source = glib::timeout_add_local_once(Duration::from_millis(16), move || {
            let Some(bp) = weak.upgrade() else {
                return;
            };
            bp.home.load_source.borrow_mut().take();
            bp.home.load_visible_covers(&bp);
        });
        *self.load_source.borrow_mut() = Some(source);
    }

    fn load_visible_covers(&self, bp: &Rc<BigPicture>) {
        let total = self.cards.borrow().len();
        if total == 0 {
            return;
        }
        // The viewport width is only reliable after the first allocation; keep
        // the trailing space in sync here, where map/scroll/width all converge.
        let margin = self.strip_box.margin_end();
        self.update_end_margin(bp);
        if self.strip_box.margin_end() != margin {
            // The scroll range just grew: put the selected card back on the
            // anchor with the real viewport width.
            self.repin(bp);
        }
        let adjustment = self.strip.hadjustment();
        let page = adjustment.page_size().max(320.0);
        let left = (adjustment.value() - page * ICON_PREFETCH_VIEWPORTS).max(0.0);
        let right = adjustment.value() + page * (1.0 + ICON_PREFETCH_VIEWPORTS);
        // Unselected cards define the pitch; the selected one is wider, and
        // the generous prefetch absorbs the difference.
        let pitch =
            (bp.size.get().icon_size as f64 + ICON_CARD_PADDING + self.strip_box.spacing() as f64)
                .max(1.0);
        let first = ((left - RAIL_ANCHOR) / pitch).floor().max(0.0) as usize;
        let last = (((right - RAIL_ANCHOR) / pitch).ceil() as usize).min(total - 1);
        let cards = self.cards.borrow();
        for card in cards.iter().take(last + 1).skip(first) {
            card.load_cover(bp);
        }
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
        let motion = animate && !bp.reduce_motion();
        if let Some(card) = self.cards.borrow().get(index) {
            card.set_selected(true, motion);
            if focus {
                card.button.grab_focus();
            }
        }
        self.scroll_to_selection(bp, index, motion);
        self.show_info(bp, &id);
        if bp.screen.get() == super::Screen::Home {
            bp.preview_game(&id);
            bp.ensure_artwork(&id);
        }
    }

    /// Scrolls the strip so the selected card lands exactly on the fixed
    /// anchor. With only one card enlarged, the stable position of card `i` is
    /// `i * pitch`, so the target does not depend on the transient reflow.
    fn scroll_to_selection(&self, bp: &Rc<BigPicture>, index: usize, animate: bool) {
        let size = bp.size.get();
        let pitch =
            (size.icon_size as f64 + ICON_CARD_PADDING + self.strip_box.spacing() as f64).max(1.0);
        let adjustment = self.strip.hadjustment();
        let upper = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
        let target = (index as f64 * pitch).clamp(adjustment.lower(), upper);
        if animate {
            self.animate_adjustment(adjustment, target);
        } else {
            adjustment.set_value(target);
        }
    }

    /// Re-applies the fixed anchor without animating, e.g. after a resize or
    /// when the rail first gets its real viewport width.
    fn repin(&self, bp: &Rc<BigPicture>) {
        let total = self.cards.borrow().len();
        if total == 0 {
            return;
        }
        let index = self.selected.get().min(total - 1);
        self.scroll_to_selection(bp, index, false);
    }

    /// Reserves enough trailing space for the last game to reach the fixed
    /// anchor too, so the selected card never drifts at the end of the rail.
    fn update_end_margin(&self, bp: &Rc<BigPicture>) {
        let adjustment = self.strip.hadjustment();
        let page = if adjustment.page_size() > 1.0 {
            adjustment.page_size()
        } else {
            (bp.ui.window.width() as f64 - 2.0 * bp.size.get().margin as f64).max(320.0)
        };
        let base = bp.size.get().icon_size as f64 + ICON_CARD_PADDING;
        let trailing = (page - RAIL_ANCHOR - base + 8.0).max(64.0) as i32;
        if self.strip_box.margin_end() != trailing {
            self.strip_box.set_margin_end(trailing);
        }
    }

    /// Smooth horizontal glide, matching the console feel. A token cancels the
    /// previous tween when the user moves again before it settles.
    fn animate_adjustment(&self, adjustment: gtk::Adjustment, target: f64) {
        let token = self.scroll_token.get() + 1;
        self.scroll_token.set(token);
        let from = adjustment.value();
        if (from - target).abs() < 0.5 {
            adjustment.set_value(target);
            return;
        }
        let cell = self.scroll_token.clone();
        let mut step = 0u32;
        const STEPS: u32 = 14;
        glib::timeout_add_local(SCROLL_FRAME, move || {
            if cell.get() != token {
                return glib::ControlFlow::Break;
            }
            step += 1;
            let progress = (step as f64 / STEPS as f64).min(1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            adjustment.set_value(from + (target - from) * eased);
            if step >= STEPS {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    pub(crate) fn show_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        self.show_info_inner(bp, game_id, true);
    }

    pub(crate) fn preview_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        self.show_info_inner(bp, game_id, false);
    }

    fn show_info_inner(&self, bp: &Rc<BigPicture>, game_id: &str, animate: bool) {
        // A mouse hover must never cut into a navigation dissolve: snapping the
        // panel back to full opacity mid-fade is what made the old and new
        // titles flash over each other.
        if !animate && self.info_transition.get() {
            return;
        }
        let same = self.info_game.borrow().as_deref() == Some(game_id);
        *self.info_game.borrow_mut() = Some(game_id.to_string());
        if same {
            // Restarting the same game must never leave the panel half faded.
            self.fade_token.set(self.fade_token.get() + 1);
            stop_animation(&self.fade);
            *self.pending_info.borrow_mut() = None;
            self.info_transition.set(false);
            self.bottom.set_opacity(1.0);
            self.bottom.set_margin_bottom(self.bottom_margin.get());
            self.fill_info(bp, game_id);
            return;
        }
        if !animate || bp.reduce_motion() || !self.bottom.is_mapped() {
            self.fade_token.set(self.fade_token.get() + 1);
            stop_animation(&self.fade);
            *self.pending_info.borrow_mut() = None;
            self.info_transition.set(false);
            self.fill_info(bp, game_id);
            self.bottom.set_opacity(1.0);
            self.bottom.set_margin_bottom(self.bottom_margin.get());
            return;
        }
        // Fade the previous title/metadata out, swap the content while it is
        // invisible, then bring the new game in from slightly below.
        *self.pending_info.borrow_mut() = Some(game_id.to_string());
        self.info_transition.set(true);
        let token = self.fade_token.get() + 1;
        self.fade_token.set(token);
        stop_animation(&self.fade);
        if self.bottom.opacity() <= 0.01 {
            // Already invisible (rapid navigation): swap immediately instead of
            // animating a fade-out that would not be visible.
            self.commit_info(bp);
            return;
        }
        let bottom = self.bottom.clone();
        let target = adw::CallbackAnimationTarget::new(move |value| bottom.set_opacity(value));
        let animation =
            adw::TimedAnimation::new(&self.bottom, self.bottom.opacity(), 0.0, 120, target);
        let cell = self.fade_token.clone();
        let weak = Rc::downgrade(bp);
        animation.connect_done(move |_| {
            if cell.get() != token {
                return;
            }
            if let Some(bp) = weak.upgrade() {
                bp.home.commit_info(&bp);
            }
        });
        animation.play();
        *self.fade.borrow_mut() = Some(animation);
    }

    /// Applies the content prepared by the fade-out. Only called from the
    /// animation completion, once the old labels are fully transparent.
    fn commit_info(&self, bp: &Rc<BigPicture>) {
        let Some(game_id) = self.pending_info.borrow_mut().take() else {
            return;
        };
        self.fill_info(bp, &game_id);
        // Let the old hero (whose artwork often has a readable title) finish
        // stepping aside before the new title fades in.
        let token = self.fade_token.get();
        let weak = Rc::downgrade(bp);
        let cell = self.fade_token.clone();
        glib::timeout_add_local_once(Duration::from_millis(80), move || {
            if cell.get() != token {
                return;
            }
            if let Some(bp) = weak.upgrade() {
                bp.home.fade_info_in(&bp, token);
            }
        });
    }

    fn fade_info_in(&self, bp: &Rc<BigPicture>, token: u64) {
        if token != self.fade_token.get() {
            return;
        }
        if bp.reduce_motion() || !self.bottom.is_mapped() {
            self.bottom.set_opacity(1.0);
            self.bottom.set_margin_bottom(self.bottom_margin.get());
            self.info_transition.set(false);
            return;
        }
        let base = self.bottom_margin.get();
        self.bottom.set_margin_bottom(base + 18);
        let bottom = self.bottom.clone();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            bottom.set_opacity(value);
            bottom.set_margin_bottom(base + ((1.0 - value) * 18.0).round() as i32);
        });
        let animation = adw::TimedAnimation::new(&self.bottom, 0.0, 1.0, 240, target);
        let weak = Rc::downgrade(bp);
        let cell = self.fade_token.clone();
        animation.connect_done(move |_| {
            if cell.get() != token {
                return;
            }
            if let Some(bp) = weak.upgrade() {
                bp.home.info_transition.set(false);
            }
        });
        animation.play();
        *self.fade.borrow_mut() = Some(animation);
    }

    fn fill_info(&self, bp: &Rc<BigPicture>, game_id: &str) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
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
        self.logo
            .set_logo(paths.logo.as_deref(), bp.reduce_motion());
        self.more.set_sensitive(true);
    }

    fn update_status_visuals(&self, bp: &Rc<BigPicture>, game: &Game) {
        let current = bp.ui.game_status(&game.id);
        let visual = status::visual(bp.lang(), current);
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
            self.logo
                .set_logo(paths.logo.as_deref(), bp.reduce_motion());
        }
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
                    card.set_asset_icon(&icon);
                }
            }
        }
        if self.info_game.borrow().as_deref() == Some(game_id) {
            self.show_info_inner(bp, game_id, false);
        }
    }

    fn clear_info(&self) {
        *self.info_game.borrow_mut() = None;
        *self.pending_info.borrow_mut() = None;
        self.info_transition.set(false);
        self.fade_token.set(self.fade_token.get() + 1);
        stop_animation(&self.fade);
        self.title.set_label("");
        self.meta.set_label("");
        self.status.set_visible(false);
        self.status_visible.set(false);
        stop_animation(&self.status_fade);
        self.status.set_opacity(1.0);
        self.logo.set_logo(None, true);
        self.bottom.set_opacity(1.0);
    }
}
