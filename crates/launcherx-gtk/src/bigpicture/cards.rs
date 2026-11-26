// SPDX-License-Identifier: GPL-3.0-or-later

//! Cover cards shared by the Big Picture home carousels and grid.
//!
//! A card owns a fixed-size slot and a small pool of signals. Grid rows rebind
//! cards while scrolling, so binding must be cheap: only the label, the
//! favorite marker and a thumbnail request change, while the widget tree stays
//! alive.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;

use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;

use crate::app::GameStatus;
use crate::jobs::CoverTarget;

use super::BigPicture;

/// Extra room around the cover. The selected card shrinks this inset to zero,
/// which makes the cover grow without moving any other card in the row.
const MAX_INSET: f64 = 6.0;
const ZOOM_STEPS: u32 = 8;
const ZOOM_FRAME: Duration = Duration::from_millis(18);
const CAPTION_HEIGHT: i32 = 28;
const CAPTION_GAP: i32 = 8;

pub(crate) struct Card {
    pub(crate) button: gtk::Button,
    slot: gtk::Fixed,
    picture: gtk::Picture,
    placeholder: gtk::Box,
    status: gtk::Box,
    status_label: gtk::Label,
    favorite: gtk::Image,
    name: gtk::Label,
    game_id: RefCell<Option<String>>,
    generation: Cell<u64>,
    base_w: Cell<i32>,
    base_h: Cell<i32>,
    slot_w: Cell<i32>,
    slot_h: Cell<i32>,
    inset: Cell<f64>,
    zoom_source: RefCell<Option<glib::SourceId>>,
    last_status: Cell<GameStatus>,
    bound_key: RefCell<Option<(String, i32, i32)>>,
}

impl Card {
    pub(crate) fn new(bp: &Rc<BigPicture>) -> Rc<Self> {
        let button = gtk::Button::builder()
            .css_classes(["bp-card"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .build();
        let box_ = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(CAPTION_GAP)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .build();

        let slot = gtk::Fixed::builder()
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["bp-cover-slot"])
            .build();

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-cover"])
            .build();
        let placeholder = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-cover-placeholder"])
            .build();
        let placeholder_icon = gtk::Image::builder()
            .icon_name("input-gaming-symbolic")
            .pixel_size(42)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .build();
        placeholder.append(&placeholder_icon);

        let status = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .visible(false)
            .css_classes(["bp-status", "bp-status-idle"])
            .build();
        let status_label = gtk::Label::builder()
            .label("")
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .css_classes(["bp-status-label"])
            .build();
        status.append(&status_label);

        let favorite = gtk::Image::builder()
            .icon_name("starred-symbolic")
            .pixel_size(18)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .css_classes(["bp-favorite"])
            .build();

        slot.put(&picture, MAX_INSET, MAX_INSET * 1.5);
        slot.put(&placeholder, 0.0, 0.0);
        slot.put(&status, 0.0, 0.0);
        slot.put(&favorite, 0.0, 0.0);
        box_.append(&slot);

        let name = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .lines(1)
            .height_request(CAPTION_HEIGHT)
            .css_classes(["bp-card-name"])
            .build();
        box_.append(&name);
        button.set_child(Some(&box_));
        button.set_focus_on_click(true);

        let card = Rc::new(Self {
            button,
            slot,
            picture,
            placeholder,
            status,
            status_label,
            favorite,
            name,
            game_id: RefCell::new(None),
            generation: Cell::new(0),
            base_w: Cell::new(180),
            base_h: Cell::new(270),
            slot_w: Cell::new(192),
            slot_h: Cell::new(288),
            inset: Cell::new(MAX_INSET),
            zoom_source: RefCell::new(None),
            last_status: Cell::new(GameStatus::Idle),
            bound_key: RefCell::new(None),
        });
        card.button.add_css_class("bp-grid-card");
        card.connect(bp);
        card
    }

    fn connect(self: &Rc<Self>, bp: &Rc<BigPicture>) {
        let weak = Rc::downgrade(bp);
        let card = self.clone();
        self.button.connect_clicked(move |_| {
            let Some(bp) = weak.upgrade() else {
                return;
            };
            if let Some(id) = card.game_id.borrow().clone() {
                bp.card_activated(&id);
            }
        });

        let weak = Rc::downgrade(bp);
        let card_for_focus = self.clone();
        self.button
            .connect_notify_local(Some("has-focus"), move |button, _| {
                if !button.has_focus() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                if let Some(id) = card_for_focus.game_id.borrow().clone() {
                    bp.card_focused(&id);
                }
            });

        let weak = Rc::downgrade(bp);
        let card_for_hover = self.clone();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(move |_, _, _| {
            let Some(bp) = weak.upgrade() else {
                return;
            };
            if let Some(id) = card_for_hover.game_id.borrow().clone() {
                bp.card_hover(&id);
            }
        });
        let weak = Rc::downgrade(bp);
        motion.connect_leave(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.card_hover_end();
            }
        });
        self.button.add_controller(motion);

        let placeholder = self.placeholder.clone();
        self.picture.connect_paintable_notify(move |picture| {
            placeholder.set_visible(picture.paintable().is_none());
        });
    }

    pub(crate) fn game_id(&self) -> Option<String> {
        self.game_id.borrow().clone()
    }

    pub(crate) fn bind(self: &Rc<Self>, bp: &Rc<BigPicture>, game: &Game, width: i32, height: i32) {
        self.set_geometry(width, height);
        let key = (game.id.clone(), width, height);
        let same = self
            .bound_key
            .borrow()
            .as_ref()
            .is_some_and(|current| current == &key)
            && self.picture.paintable().is_some();
        *self.game_id.borrow_mut() = Some(game.id.clone());
        self.name.set_label(&game.name);
        self.favorite.set_visible(game.is_favorite());
        self.set_status(bp.lang(), bp.ui.game_status(&game.id));
        if same {
            return;
        }
        *self.bound_key.borrow_mut() = Some(key);

        // A rebind must never show the previous game's cover while the new
        // thumbnail is being decoded.
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_file(None::<&gio::File>);
        self.placeholder.set_visible(true);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let Some(path) = bp.ui.cover_path_for_game(game, false) else {
            return;
        };
        let scale = bp.ui.thumb_scale();
        bp.ui.request_cover_thumb(
            CoverTarget::BigPicture(game.id.clone()),
            generation,
            &path,
            (self.slot_w.get() * scale).max(1) as u32,
            (self.slot_h.get() * scale).max(1) as u32,
        );
    }

    pub(crate) fn apply_thumbnail(&self, path: &Path) {
        self.picture.set_file(Some(&gio::File::for_path(path)));
    }

    /// Rebinds after the stored cover changed. A plain `bind` intentionally
    /// skips equal keys, which would keep the previous image on screen.
    pub(crate) fn reload(
        self: &Rc<Self>,
        bp: &Rc<BigPicture>,
        game: &Game,
        width: i32,
        height: i32,
    ) {
        self.bound_key.borrow_mut().take();
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_file(None::<&gio::File>);
        self.placeholder.set_visible(true);
        self.bind(bp, game, width, height);
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.get()
    }

    pub(crate) fn unbind(&self) {
        self.generation.set(self.generation.get() + 1);
        self.game_id.borrow_mut().take();
        self.bound_key.borrow_mut().take();
        self.name.set_label("");
        self.favorite.set_visible(false);
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_file(None::<&gio::File>);
        self.placeholder.set_visible(true);
        self.status.set_visible(false);
        self.status_label.set_label("");
        self.status.remove_css_class("bp-status-launching");
        self.status.remove_css_class("bp-status-running");
        self.status.remove_css_class("bp-status-stopping");
        self.status.remove_css_class("bp-status-error");
        self.status.add_css_class("bp-status-idle");
        self.last_status.set(GameStatus::Idle);
        self.button.remove_css_class("bp-card-selected");
        if let Some(source) = self.zoom_source.borrow_mut().take() {
            source.remove();
        }
        self.inset.set(MAX_INSET);
    }

    pub(crate) fn set_selected(self: &Rc<Self>, selected: bool, animate: bool) {
        let was_selected = self.button.has_css_class("bp-card-selected");
        if was_selected != selected {
            if selected {
                self.button.add_css_class("bp-card-selected");
            } else {
                self.button.remove_css_class("bp-card-selected");
            }
        }
        let target = if selected { 0.0 } else { MAX_INSET };
        let from = self.inset.get();
        if (from - target).abs() < f64::EPSILON {
            return;
        }
        if let Some(source) = self.zoom_source.borrow_mut().take() {
            source.remove();
        }
        if !animate {
            self.set_inset(target);
            return;
        }
        let card = self.clone();
        let mut step = 0u32;
        let source = glib::timeout_add_local(ZOOM_FRAME, move || {
            step += 1;
            let progress = (step as f64 / ZOOM_STEPS as f64).min(1.0);
            card.set_inset(from + (target - from) * progress);
            if step >= ZOOM_STEPS {
                card.zoom_source.borrow_mut().take();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *self.zoom_source.borrow_mut() = Some(source);
    }

    pub(crate) fn set_status(&self, lang: Lang, status: GameStatus) {
        if self.last_status.get() == status {
            return;
        }
        self.last_status.set(status);
        self.set_status_visual(status, lang);
    }

    fn set_status_visual(&self, status: GameStatus, lang: Lang) {
        for class in [
            "bp-status-idle",
            "bp-status-launching",
            "bp-status-running",
            "bp-status-stopping",
            "bp-status-error",
        ] {
            self.status.remove_css_class(class);
        }
        let (text, class) = match status {
            GameStatus::Idle => {
                self.status.set_visible(false);
                self.status.add_css_class("bp-status-idle");
                return;
            }
            GameStatus::Launching => (i18n::tr(lang, "bp_status_launching"), "bp-status-launching"),
            GameStatus::Running => (i18n::tr(lang, "bp_status_running"), "bp-status-running"),
            GameStatus::Stopping => (i18n::tr(lang, "bp_status_stopping"), "bp-status-stopping"),
            GameStatus::Error => (i18n::tr(lang, "bp_status_error"), "bp-status-error"),
        };
        self.status.add_css_class(class);
        self.status_label.set_label(text);
        self.status.set_visible(true);
    }

    fn set_geometry(&self, width: i32, height: i32) {
        let width = width.max(80);
        let height = height.max(120);
        if self.base_w.get() == width && self.base_h.get() == height {
            return;
        }
        self.base_w.set(width);
        self.base_h.set(height);
        let slot_w = width + (MAX_INSET as i32) * 2;
        let slot_h = height + (MAX_INSET as i32) * 3;
        self.slot_w.set(slot_w);
        self.slot_h.set(slot_h);
        self.slot.set_size_request(slot_w, slot_h);
        self.placeholder.set_size_request(slot_w, slot_h);
        self.status.set_size_request(slot_w, slot_h);
        self.name.set_width_request(slot_w);
        self.slot
            .move_(&self.favorite, (slot_w - 30).max(0) as f64, 9.0);
        self.favorite.set_size_request(24, 24);
        self.set_inset(if self.button.has_css_class("bp-card-selected") {
            0.0
        } else {
            MAX_INSET
        });
    }

    fn set_inset(&self, inset: f64) {
        let inset = inset.clamp(0.0, MAX_INSET);
        self.inset.set(inset);
        let slot_w = self.slot_w.get() as f64;
        let slot_h = self.slot_h.get() as f64;
        let width = (slot_w - inset * 2.0).max(1.0);
        let height = (slot_h - inset * 3.0).max(1.0);
        self.picture
            .set_size_request(width.round() as i32, height.round() as i32);
        self.slot.move_(&self.picture, inset, inset * 1.5);
    }
}

/// Square icon shown in the PS5-style home strip.
///
/// The same fixed-slot technique as the grid cards keeps the row from moving
/// when the selection grows. A real SteamGridDB icon can replace the cover
/// thumbnail without changing the card geometry.
pub(crate) struct IconCard {
    pub(crate) button: gtk::Button,
    view: gtk::ScrolledWindow,
    slot: gtk::Fixed,
    picture: gtk::Picture,
    placeholder: gtk::Box,
    game_id: RefCell<Option<String>>,
    generation: Cell<u64>,
    slot_size: Cell<i32>,
    max_inset: Cell<f64>,
    inset: Cell<f64>,
    zoom_source: RefCell<Option<glib::SourceId>>,
    using_asset_icon: Cell<bool>,
    bound_key: RefCell<Option<(String, i32)>>,
}

impl IconCard {
    pub(crate) fn new(bp: &Rc<BigPicture>) -> Rc<Self> {
        let button = gtk::Button::builder()
            .css_classes(["bp-icon-card"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .hexpand(false)
            .vexpand(false)
            .build();
        let slot = gtk::Fixed::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["bp-icon-slot"])
            .build();
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-icon"])
            .build();
        let placeholder = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-cover-placeholder"])
            .build();
        let placeholder_icon = gtk::Image::builder()
            .icon_name("input-gaming-symbolic")
            .pixel_size(28)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .build();
        placeholder.append(&placeholder_icon);
        slot.put(&picture, 0.0, 0.0);
        slot.put(&placeholder, 0.0, 0.0);
        let view = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(false)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .child(&slot)
            .build();
        button.set_child(Some(&view));

        let card = Rc::new(Self {
            button,
            view,
            slot,
            picture,
            placeholder,
            game_id: RefCell::new(None),
            generation: Cell::new(0),
            slot_size: Cell::new(0),
            max_inset: Cell::new(0.0),
            inset: Cell::new(0.0),
            zoom_source: RefCell::new(None),
            using_asset_icon: Cell::new(false),
            bound_key: RefCell::new(None),
        });
        card.connect(bp);
        card
    }

    fn connect(self: &Rc<Self>, bp: &Rc<BigPicture>) {
        let weak = Rc::downgrade(bp);
        let card = Rc::downgrade(self);
        self.button.connect_clicked(move |_| {
            let (Some(bp), Some(card)) = (weak.upgrade(), card.upgrade()) else {
                return;
            };
            if let Some(id) = card.game_id.borrow().clone() {
                bp.card_activated(&id);
            }
        });

        let weak = Rc::downgrade(bp);
        let card_for_focus = Rc::downgrade(self);
        self.button
            .connect_notify_local(Some("has-focus"), move |button, _| {
                if !button.has_focus() {
                    return;
                }
                let (Some(bp), Some(card)) = (weak.upgrade(), card_for_focus.upgrade()) else {
                    return;
                };
                if let Some(id) = card.game_id.borrow().clone() {
                    bp.card_focused(&id);
                }
            });

        let weak = Rc::downgrade(bp);
        let card_for_hover = Rc::downgrade(self);
        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(move |_, _, _| {
            let (Some(bp), Some(card)) = (weak.upgrade(), card_for_hover.upgrade()) else {
                return;
            };
            if let Some(id) = card.game_id.borrow().clone() {
                bp.card_hover(&id);
            }
        });
        let weak = Rc::downgrade(bp);
        motion.connect_leave(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.card_hover_end();
            }
        });
        self.button.add_controller(motion);

        let placeholder = self.placeholder.clone();
        self.picture.connect_paintable_notify(move |picture| {
            placeholder.set_visible(picture.paintable().is_none());
        });
    }

    pub(crate) fn game_id(&self) -> Option<String> {
        self.game_id.borrow().clone()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.get()
    }

    pub(crate) fn outer_size(&self) -> i32 {
        self.slot_size.get()
    }

    pub(crate) fn bind(self: &Rc<Self>, bp: &Rc<BigPicture>, game: &Game, size: i32) {
        self.set_geometry(size);
        let key = (game.id.clone(), size);
        let same = self
            .bound_key
            .borrow()
            .as_ref()
            .is_some_and(|current| current == &key)
            && self.picture.paintable().is_some();
        *self.game_id.borrow_mut() = Some(game.id.clone());
        if same {
            return;
        }
        *self.bound_key.borrow_mut() = Some(key);
        self.using_asset_icon.set(false);
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_file(None::<&gio::File>);
        self.placeholder.set_visible(true);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let Some(path) = bp.ui.cover_path_for_game(game, false) else {
            return;
        };
        let scale = bp.ui.thumb_scale();
        bp.ui.request_cover_thumb(
            CoverTarget::BigPicture(game.id.clone()),
            generation,
            &path,
            (self.slot_size.get() * scale).max(1) as u32,
            (self.slot_size.get() * scale).max(1) as u32,
        );
    }

    pub(crate) fn apply_thumbnail(&self, path: &Path) {
        if self.using_asset_icon.get() {
            return;
        }
        self.picture.set_file(Some(&gio::File::for_path(path)));
    }

    /// Uses the real square SteamGridDB icon instead of the cropped cover.
    pub(crate) fn apply_icon(&self, path: &Path) {
        if !path.is_file() {
            return;
        }
        self.using_asset_icon.set(true);
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_file(Some(&gio::File::for_path(path)));
    }

    pub(crate) fn reload(self: &Rc<Self>, bp: &Rc<BigPicture>, game: &Game, size: i32) {
        self.bound_key.borrow_mut().take();
        self.using_asset_icon.set(false);
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_file(None::<&gio::File>);
        self.placeholder.set_visible(true);
        self.bind(bp, game, size);
    }

    pub(crate) fn set_selected(self: &Rc<Self>, selected: bool, animate: bool) {
        let was = self.button.has_css_class("bp-icon-selected");
        if was != selected {
            if selected {
                self.button.add_css_class("bp-icon-selected");
            } else {
                self.button.remove_css_class("bp-icon-selected");
            }
        }
        let target = if selected { 0.0 } else { self.max_inset.get() };
        let from = self.inset.get();
        if (from - target).abs() < f64::EPSILON {
            return;
        }
        if let Some(source) = self.zoom_source.borrow_mut().take() {
            source.remove();
        }
        if !animate {
            self.set_inset(target);
            return;
        }
        let card = self.clone();
        let mut step = 0u32;
        let source = glib::timeout_add_local(ZOOM_FRAME, move || {
            step += 1;
            let progress = (step as f64 / ZOOM_STEPS as f64).min(1.0);
            card.set_inset(from + (target - from) * progress);
            if step >= ZOOM_STEPS {
                card.zoom_source.borrow_mut().take();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *self.zoom_source.borrow_mut() = Some(source);
    }

    fn set_geometry(&self, size: i32) {
        let size = size.max(48);
        let max_inset = (size as f64 * 0.125).round().max(2.0);
        let slot = (size as f64 + max_inset * 2.0).round() as i32;
        if self.slot_size.get() == slot && (self.max_inset.get() - max_inset).abs() < f64::EPSILON {
            return;
        }
        self.slot_size.set(slot);
        self.max_inset.set(max_inset);
        self.view.set_size_request(slot, slot);
        self.slot.set_size_request(slot, slot);
        self.placeholder.set_size_request(slot, slot);
        self.set_inset(if self.button.has_css_class("bp-icon-selected") {
            0.0
        } else {
            max_inset
        });
    }

    fn set_inset(&self, inset: f64) {
        let inset = inset.clamp(0.0, self.max_inset.get());
        self.inset.set(inset);
        let slot = self.slot_size.get() as f64;
        let size = (slot - inset * 2.0).max(1.0);
        self.picture
            .set_size_request(size.round() as i32, size.round() as i32);
        self.slot.move_(&self.picture, inset, inset);
    }
}
