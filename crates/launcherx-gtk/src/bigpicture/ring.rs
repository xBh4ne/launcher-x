// SPDX-License-Identifier: GPL-3.0-or-later

//! Flat focus outline for cards.
//!
//! The outline is a CSS outline on the card's slot: it is painted outside the
//! artwork, follows the slot's border radius, and never participates in the
//! layout. The cover accent is quantised to a small fixed palette so changing
//! selection never reparses a CSS provider for the whole display; only widget
//! classes change, which keeps fast scrolling cheap.

use std::cell::{Cell, RefCell};

use adw::prelude::*;

const PALETTE: [(&str, u32); 16] = [
    ("bp-focus-red", 0xff8a80),
    ("bp-focus-orange", 0xffb74d),
    ("bp-focus-amber", 0xffd54f),
    ("bp-focus-yellow", 0xfff176),
    ("bp-focus-lime", 0xdce775),
    ("bp-focus-green", 0x81c784),
    ("bp-focus-teal", 0x4db6ac),
    ("bp-focus-cyan", 0x4dd0e1),
    ("bp-focus-blue", 0x64b5f6),
    ("bp-focus-indigo", 0x7986cb),
    ("bp-focus-purple", 0xba68c8),
    ("bp-focus-pink", 0xf06292),
    ("bp-focus-brown", 0xbcaaa4),
    ("bp-focus-grey", 0xcfd8dc),
    ("bp-focus-white", 0xffffff),
    ("bp-focus-gold", 0xe6c27a),
];

pub(crate) struct RingStyle {
    target: gtk::Widget,
    color_class: RefCell<Option<&'static str>>,
    selected: Cell<bool>,
}

impl RingStyle {
    pub(crate) fn new(target: &impl IsA<gtk::Widget>) -> Self {
        let target = target.clone().upcast::<gtk::Widget>();
        target.add_css_class("bp-focus");
        Self {
            target,
            color_class: RefCell::new(None),
            selected: Cell::new(false),
        }
    }

    pub(crate) fn set_selected(&self, selected: bool) {
        if self.selected.replace(selected) != selected {
            self.apply();
        }
    }

    pub(crate) fn set_color(&self, color: Option<u32>) {
        let next = color.map(nearest_class).unwrap_or("bp-focus-white");
        let mut current = self.color_class.borrow_mut();
        if current.as_deref() == Some(next) {
            return;
        }
        if let Some(previous) = current.take() {
            self.target.remove_css_class(previous);
        }
        *current = Some(next);
        drop(current);
        self.apply();
    }

    fn apply(&self) {
        let Some(class) = *self.color_class.borrow() else {
            return;
        };
        if self.selected.get() {
            self.target.add_css_class(class);
        } else {
            self.target.remove_css_class(class);
        }
    }
}

/// Picks the closest readable palette entry. A distance in RGB is enough:
/// the palette is intentionally broad and every entry is already lifted for
/// contrast against dark artwork.
fn nearest_class(color: u32) -> &'static str {
    let r = ((color >> 16) & 0xff) as i32;
    let g = ((color >> 8) & 0xff) as i32;
    let b = (color & 0xff) as i32;
    let mut best = PALETTE[PALETTE.len() - 1].0;
    let mut best_distance = i32::MAX;
    for (class, candidate) in PALETTE {
        let cr = ((candidate >> 16) & 0xff) as i32;
        let cg = ((candidate >> 8) & 0xff) as i32;
        let cb = (candidate & 0xff) as i32;
        let distance = (r - cr).pow(2) + (g - cg).pow(2) + (b - cb).pow(2);
        if distance < best_distance {
            best_distance = distance;
            best = class;
        }
    }
    best
}
