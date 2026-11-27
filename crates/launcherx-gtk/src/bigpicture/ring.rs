// SPDX-License-Identifier: GPL-3.0-or-later

//! Flat focus outline for cards.
//!
//! The outline is a CSS outline on the card's slot: it is painted outside the
//! artwork, follows the slot's border radius, and never participates in the
//! layout, so selecting a card cannot move the grid. The colour comes from the
//! cover palette and fades softly.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;

#[derive(Default)]
pub(crate) struct RingStyle {
    class: String,
    provider: gtk::CssProvider,
    color: Cell<Option<u32>>,
    selected: Cell<bool>,
}

impl RingStyle {
    pub(crate) fn new(target: &impl IsA<gtk::Widget>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let class = format!("bp-focus-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        target.add_css_class(&class);
        let provider = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 3,
            );
        }
        let ring = Self {
            class,
            provider,
            color: Cell::new(None),
            selected: Cell::new(false),
        };
        ring.refresh();
        ring
    }

    pub(crate) fn set_selected(&self, selected: bool) {
        if self.selected.replace(selected) != selected {
            self.refresh();
        }
    }

    pub(crate) fn set_color(&self, color: Option<u32>) {
        self.color.set(color);
        self.refresh();
    }

    fn refresh(&self) {
        let color = if self.selected.get() {
            let color = self.color.get().unwrap_or(0xffffff);
            let r = (color >> 16) & 0xff;
            let g = (color >> 8) & 0xff;
            let b = color & 0xff;
            format!("rgba({r}, {g}, {b}, 0.95)")
        } else {
            "transparent".to_string()
        };
        let css = format!(
            ".{0} {{ outline-style: solid; outline-width: 2px; outline-offset: 2px; outline-color: {1}; transition: outline-color 260ms ease; }}",
            self.class, color
        );
        self.provider.load_from_string(&css);
    }
}
