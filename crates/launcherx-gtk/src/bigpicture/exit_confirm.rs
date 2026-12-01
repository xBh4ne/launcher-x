// SPDX-License-Identifier: GPL-3.0-or-later

//! Controller-first confirmation window for leaving Big Picture.
//!
//! An `adw::AlertDialog` cannot be driven by the gamepad: its internal
//! buttons are not reachable from the pad input pipeline, so the exit
//! confirmation was mouse and keyboard only. This window owns two ordinary
//! buttons that Big Picture focuses and activates itself, while keyboard and
//! mouse keep working through GTK.

use std::cell::Cell;

use adw::prelude::*;

use launcherx_core::i18n::{self, Lang};

pub(crate) struct ExitConfirm {
    window: adw::Window,
    cancel: gtk::Button,
    exit: gtk::Button,
    body: gtk::Label,
    /// `false` selects cancel, `true` selects the exit action.
    on_exit: Cell<bool>,
}

impl ExitConfirm {
    pub(crate) fn new(lang: Lang, parent: &adw::ApplicationWindow) -> Self {
        let window = adw::Window::builder()
            .transient_for(parent)
            .modal(true)
            .resizable(false)
            .default_width(420)
            .build();
        window.set_title(Some(i18n::tr(lang, "exit_big_picture")));

        let title = gtk::Label::builder()
            .label(i18n::tr(lang, "bp_exit_confirm_title"))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["title-2"])
            .build();
        let body = gtk::Label::builder()
            .label(i18n::tr(lang, "bp_exit_confirm_body"))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();

        let cancel = gtk::Button::with_label(i18n::tr(lang, "cancel"));
        cancel.add_css_class("suggested-action");
        cancel.set_hexpand(true);
        let exit = gtk::Button::with_label(i18n::tr(lang, "exit_big_picture"));
        exit.add_css_class("destructive-action");
        exit.set_hexpand(true);

        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .homogeneous(true)
            .build();
        actions.append(&cancel);
        actions.append(&exit);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        content.append(&title);
        content.append(&body);
        content.append(&actions);
        window.set_content(Some(&content));
        window.set_default_widget(Some(&cancel));

        let this = Self {
            window,
            cancel,
            exit,
            body,
            on_exit: Cell::new(false),
        };
        // Escape and the close button dismiss without leaving.
        let weak = this.window.downgrade();
        this.window.connect_close_request(move |_| {
            if let Some(window) = weak.upgrade() {
                window.set_visible(false);
            }
            glib::Propagation::Stop
        });
        this
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    /// Shows the confirmation with the text for the current state.
    pub(crate) fn show(&self, body: &str) {
        if self.window.is_visible() {
            return;
        }
        self.body.set_label(body);
        self.select(false);
        self.window.present();
    }

    pub(crate) fn hide(&self) {
        self.window.set_visible(false);
    }

    /// D-pad navigation: both directions toggle between the two actions.
    pub(crate) fn navigate(&self) {
        self.select(!self.on_exit.get());
    }

    pub(crate) fn back(&self) {
        self.hide();
    }

    /// A button press: activate whichever action is selected.
    pub(crate) fn activate(&self) {
        if self.on_exit.get() {
            self.exit.emit_clicked();
        } else {
            self.cancel.emit_clicked();
        }
    }

    pub(crate) fn cancel_button(&self) -> &gtk::Button {
        &self.cancel
    }

    pub(crate) fn exit_button(&self) -> &gtk::Button {
        &self.exit
    }

    fn select(&self, exit: bool) {
        self.on_exit.set(exit);
        let target = if exit { &self.exit } else { &self.cancel };
        target.grab_focus();
    }
}
