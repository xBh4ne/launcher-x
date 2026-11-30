// SPDX-License-Identifier: GPL-3.0-or-later

//! Console-style launch overlay.
//!
//! The overlay covers the whole Big Picture window with a themed scrim, the
//! selected game's cover/logo and a discreet progress indicator. It is a single
//! set of widgets reused for every launch; only its content and opacity change.
//! It never participates in the launcher layout.

use std::cell::{Cell, RefCell};
use std::path::Path;

use adw::prelude::*;

use launcherx_core::i18n::{self, Lang};
use launcherx_core::model::Game;

use super::layers::stop_animation;

const FADE_MS: u32 = 420;
const OUT_MS: u32 = 340;
const COVER_START: i32 = 110;

pub(crate) struct LaunchOverlay {
    pub(crate) root: gtk::Overlay,
    scrim: gtk::Box,
    content: gtk::Box,
    cover_view: gtk::ScrolledWindow,
    cover_slot: gtk::Fixed,
    cover: gtk::Picture,
    logo_view: gtk::ScrolledWindow,
    logo_slot: gtk::Fixed,
    logo: gtk::Picture,
    title: gtk::Label,
    status: gtk::Label,
    spinner: gtk::Spinner,
    cancel: gtk::Button,
    cover_w: Cell<i32>,
    cover_h: Cell<i32>,
    game_id: RefCell<Option<String>>,
    cover_generation: Cell<u64>,
    fade: RefCell<Option<adw::TimedAnimation>>,
    cover_anim: RefCell<Option<adw::TimedAnimation>>,
}

impl LaunchOverlay {
    pub(crate) fn new(lang: Lang) -> Self {
        let scrim = gtk::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["bp-launch-scrim"])
            .build();

        let cover = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .css_classes(["bp-launch-cover-image"])
            .build();
        let cover_slot = gtk::Fixed::builder()
            .halign(gtk::Align::Center)
            .overflow(gtk::Overflow::Hidden)
            .build();
        cover_slot.put(&cover, 0.0, 0.0);
        let cover_view = frame(&cover_slot, "bp-launch-cover");
        let logo = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .visible(false)
            .css_classes(["bp-launch-logo"])
            .build();
        let logo_slot = gtk::Fixed::builder()
            .halign(gtk::Align::Center)
            .overflow(gtk::Overflow::Hidden)
            .visible(false)
            .build();
        logo_slot.put(&logo, 0.0, 0.0);
        let logo_view = frame(&logo_slot, "bp-launch-logo-slot");
        logo_view.set_visible(false);
        let title = gtk::Label::builder()
            .label("")
            .justify(gtk::Justification::Center)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(34)
            .lines(2)
            .css_classes(["bp-launch-title"])
            .build();
        let status = gtk::Label::builder()
            .label("")
            .justify(gtk::Justification::Center)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(52)
            .css_classes(["bp-launch-status"])
            .build();
        let spinner = gtk::Spinner::builder()
            .width_request(22)
            .height_request(22)
            .css_classes(["bp-launch-spinner"])
            .build();
        let cancel = gtk::Button::builder()
            .label(i18n::tr(lang, "cancel"))
            .css_classes(["bp-launch-cancel"])
            .visible(false)
            .build();
        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(14)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        actions.append(&spinner);
        actions.append(&cancel);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["bp-launch-panel"])
            .build();
        content.append(&logo_view);
        content.append(&cover_view);
        content.append(&title);
        content.append(&status);
        content.append(&actions);

        let root = gtk::Overlay::builder()
            .hexpand(true)
            .vexpand(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .visible(false)
            .css_classes(["bp-launch-overlay"])
            .child(&scrim)
            .build();
        root.add_overlay(&content);

        Self {
            root,
            scrim,
            content,
            cover_view,
            cover_slot,
            cover,
            logo_view,
            logo_slot,
            logo,
            title,
            status,
            spinner,
            cancel,
            cover_w: Cell::new(280),
            cover_h: Cell::new(420),
            game_id: RefCell::new(None),
            cover_generation: Cell::new(0),
            fade: RefCell::new(None),
            cover_anim: RefCell::new(None),
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.root.is_visible()
    }

    pub(crate) fn cancel_button(&self) -> &gtk::Button {
        &self.cancel
    }

    pub(crate) fn set_cancel_visible(&self, visible: bool) {
        self.cancel.set_visible(visible);
    }

    pub(crate) fn set_cancel_sensitive(&self, sensitive: bool) {
        self.cancel.set_sensitive(sensitive);
    }

    pub(crate) fn set_status(&self, message: &str) {
        self.status.set_label(message);
    }

    pub(crate) fn show(
        &self,
        game: &Game,
        cover: Option<&Path>,
        logo: Option<&Path>,
        cover_size: (i32, i32),
        lang: Lang,
        reduce_motion: bool,
    ) -> u64 {
        stop_animation(&self.fade);
        stop_animation(&self.cover_anim);
        *self.game_id.borrow_mut() = Some(game.id.clone());
        let generation = self.cover_generation.get() + 1;
        self.cover_generation.set(generation);
        self.cover_w.set(cover_size.0.max(120));
        self.cover_h.set(cover_size.1.max(180));
        self.cover.set_paintable(None::<&gtk::gdk::Texture>);
        self.cover.set_file(None::<&gio::File>);
        if let Some(path) = cover.filter(|path| path.is_file()) {
            // Animated WebP/GIF cannot be rendered by GtkPicture. Static files
            // can show immediately; the thumbnail request replaces both.
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
                self.cover.set_file(Some(&gio::File::for_path(path)));
            }
        }
        self.logo.set_paintable(None::<&gtk::gdk::Texture>);
        self.logo.set_file(None::<&gio::File>);
        let has_logo = logo.is_some_and(|path| path.is_file());
        if let Some(path) = logo.filter(|path| path.is_file()) {
            self.logo.set_file(Some(&gio::File::for_path(path)));
        }
        self.logo.set_visible(has_logo);
        self.logo_slot.set_visible(has_logo);
        self.logo_view.set_visible(has_logo);
        self.title.set_visible(!has_logo);
        self.title.set_label(&game.name);
        let logo_h = (self.cover_h.get() / 4).clamp(60, 200);
        self.logo_view.set_size_request(self.cover_w.get(), logo_h);
        self.logo_slot.set_size_request(self.cover_w.get(), logo_h);
        self.logo.set_size_request(self.cover_w.get(), logo_h);
        self.logo_slot.move_(&self.logo, 0.0, 0.0);
        self.status.set_label(&format!(
            "{} {}…",
            i18n::tr(lang, "bp_launching_game"),
            game.name
        ));
        self.root.set_visible(true);
        self.spinner.set_spinning(true);
        self.root.set_opacity(0.0);
        self.scrim.set_opacity(1.0);
        self.content.set_opacity(1.0);

        if reduce_motion {
            self.root.set_opacity(1.0);
            self.set_cover_size(self.cover_w.get(), self.cover_h.get());
            return generation;
        }
        let start_h = (COVER_START as f64 * 1.5).round() as i32;
        self.set_cover_size(COVER_START, start_h);

        let cover = self.cover.clone();
        let cover_slot = self.cover_slot.clone();
        let cover_view = self.cover_view.clone();
        let target_w = self.cover_w.get();
        let target_h = self.cover_h.get();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            let w = (COVER_START as f64 + (target_w - COVER_START) as f64 * value).round() as i32;
            let h = (start_h as f64 + (target_h - start_h) as f64 * value).round() as i32;
            cover_slot.set_size_request(w, h);
            cover.set_size_request(w, h);
            cover_view.set_size_request(w, h);
        });
        let cover_animation = adw::TimedAnimation::new(&self.cover, 0.0, 1.0, FADE_MS, target);
        cover_animation.play();
        *self.cover_anim.borrow_mut() = Some(cover_animation);

        let root = self.root.clone();
        let target = adw::CallbackAnimationTarget::new(move |value| root.set_opacity(value));
        let animation = adw::TimedAnimation::new(&self.root, 0.0, 1.0, FADE_MS, target);
        animation.play();
        *self.fade.borrow_mut() = Some(animation);
        generation
    }

    /// Applies a decoded cover from the shared thumbnail worker. Animated
    /// originals cannot be given to GtkPicture directly, so this is the only
    /// path used by the launch overlay.
    pub(crate) fn apply_thumbnail(&self, game_id: &str, generation: u64, path: Option<&Path>) {
        if self.game_id.borrow().as_deref() != Some(game_id)
            || generation != self.cover_generation.get()
        {
            return;
        }
        let Some(path) = path else {
            // Keep the static original that show() may already have set.
            return;
        };
        self.cover.set_paintable(None::<&gtk::gdk::Texture>);
        self.cover.set_file(Some(&gio::File::for_path(path)));
    }

    pub(crate) fn hide(&self, reduce_motion: bool) {
        stop_animation(&self.fade);
        stop_animation(&self.cover_anim);
        if reduce_motion {
            self.root.set_opacity(0.0);
            self.root.set_visible(false);
            self.spinner.set_spinning(false);
            return;
        }
        let root = self.root.clone();
        let spinner = self.spinner.clone();
        let target = adw::CallbackAnimationTarget::new(move |value| root.set_opacity(value));
        let animation =
            adw::TimedAnimation::new(&self.root, self.root.opacity(), 0.0, OUT_MS, target);
        let root = self.root.clone();
        animation.connect_done(move |_| {
            root.set_visible(false);
            spinner.set_spinning(false);
        });
        animation.play();
        *self.fade.borrow_mut() = Some(animation);
    }

    fn set_cover_size(&self, width: i32, height: i32) {
        self.cover_view.set_size_request(width, height);
        self.cover_slot.set_size_request(width, height);
        self.cover.set_size_request(width, height);
        self.cover_slot.move_(&self.cover, 0.0, 0.0);
    }
}

fn frame(child: &impl IsA<gtk::Widget>, css: &str) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(false)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .child(child)
        .css_classes([css])
        .build()
}
