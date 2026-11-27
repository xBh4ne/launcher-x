// SPDX-License-Identifier: GPL-3.0-or-later

//! Flat focus outline.
//!
//! The ring is painted with Cairo so it can sit *inside* the cover bounds: a
//! border or a size request that grows on selection would move the card and
//! the surrounding grid. It is a single flat stroke with a short fade, no
//! rotating gradient.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;

use super::layers::stop_animation;

const STROKE: f64 = 2.0;
/// A little inset keeps the stroke readable over the artwork edge.
const INSET: f64 = 0.0;
/// Opacity 0 -> 0.95 in 320 ms after a short beat.
const FADE_DELAY: Duration = Duration::from_millis(90);
const FADE_IN: u32 = 320;
const FADE_OUT: u32 = 220;

/// Flat cream outline, matching the rest of the focus styling.
const RING: (f64, f64, f64) = (
    0xdb as f64 / 255.0,
    0xbd as f64 / 255.0,
    0xa1 as f64 / 255.0,
);

pub(crate) struct SelectionRing {
    pub(crate) area: gtk::DrawingArea,
    active: Rc<Cell<bool>>,
    color: Rc<Cell<(f64, f64, f64)>>,
    delay_token: Cell<u64>,
    fade: Rc<RefCell<Option<adw::TimedAnimation>>>,
}

impl SelectionRing {
    pub(crate) fn new(radius: f64) -> Self {
        let active = Rc::new(Cell::new(false));
        let color = Rc::new(Cell::new(RING));
        let radius_cell = Rc::new(Cell::new(radius));
        // The area is always visible and always the same size as the artwork:
        // showing/hiding it must never change the card's measure.
        let area = gtk::DrawingArea::builder()
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .opacity(0.0)
            .css_classes(["bp-ring-area"])
            .build();
        {
            let active = active.clone();
            let color = color.clone();
            let radius = radius_cell.clone();
            area.set_draw_func(move |_area, context, width, height| {
                if active.get() {
                    draw_ring(context, width, height, radius.get(), color.get());
                }
            });
        }
        Self {
            area,
            active,
            color,
            delay_token: Cell::new(0),
            fade: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn set_selected(&self, selected: bool) {
        if selected == self.active.get() {
            return;
        }
        self.active.set(selected);
        let token = self.delay_token.get() + 1;
        self.delay_token.set(token);
        stop_animation(&self.fade);
        self.area.queue_draw();
        if selected {
            self.area.set_opacity(0.0);
            let delay_token = self.delay_token.clone();
            let active = self.active.clone();
            let fade = self.fade.clone();
            let weak = self.area.downgrade();
            glib::timeout_add_local_once(FADE_DELAY, move || {
                if delay_token.get() != token || !active.get() {
                    return;
                }
                let Some(area) = weak.upgrade() else {
                    return;
                };
                let weak = area.downgrade();
                let target = adw::CallbackAnimationTarget::new(move |value| {
                    if let Some(area) = weak.upgrade() {
                        area.set_opacity(value);
                    }
                });
                let animation = adw::TimedAnimation::new(&area, 0.0, 0.95, FADE_IN, target);
                animation.play();
                *fade.borrow_mut() = Some(animation);
            });
        } else {
            let active = self.active.clone();
            let fade = self.fade.clone();
            let weak = self.area.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |value| {
                if let Some(area) = weak.upgrade() {
                    area.set_opacity(value);
                }
            });
            let animation =
                adw::TimedAnimation::new(&self.area, self.area.opacity(), 0.0, FADE_OUT, target);
            let area = self.area.downgrade();
            animation.connect_done(move |_| {
                if let Some(area) = area.upgrade() {
                    active.set(false);
                    area.queue_draw();
                }
            });
            animation.play();
            *fade.borrow_mut() = Some(animation);
        }
    }

    pub(crate) fn set_size(&self, width: i32, height: i32) {
        self.area.set_size_request(width.max(1), height.max(1));
    }

    /// Uses the cover's sampled colour, or the flat cream default when the
    /// thumbnail has not been decoded yet.
    pub(crate) fn set_color(&self, color: Option<u32>) {
        let rgb = match color {
            Some(color) => (
                ((color >> 16) & 0xff) as f64 / 255.0,
                ((color >> 8) & 0xff) as f64 / 255.0,
                (color & 0xff) as f64 / 255.0,
            ),
            None => RING,
        };
        self.color.set(rgb);
        self.area.queue_draw();
    }
}

fn draw_ring(
    context: &gtk::cairo::Context,
    width: i32,
    height: i32,
    radius: f64,
    color: (f64, f64, f64),
) {
    let width = width as f64;
    let height = height as f64;
    if width < 4.0 || height < 4.0 {
        return;
    }
    let inset = INSET + STROKE / 2.0;
    let left = inset;
    let top = inset;
    let right = width - inset;
    let bottom = height - inset;
    let corner = (radius - inset)
        .max(0.5)
        .min((right - left).min(bottom - top) / 2.0);
    context.set_line_width(STROKE);
    context.set_line_cap(gtk::cairo::LineCap::Round);
    context.set_line_join(gtk::cairo::LineJoin::Round);
    context.set_source_rgb(color.0, color.1, color.2);

    // Rounded rectangle path, drawn once with a flat colour.
    let pi = std::f64::consts::PI;
    context.new_path();
    context.arc(left + corner, top + corner, corner, pi, 1.5 * pi);
    context.arc(right - corner, top + corner, corner, -0.5 * pi, 0.0);
    context.arc(right - corner, bottom - corner, corner, 0.0, 0.5 * pi);
    context.arc(left + corner, bottom - corner, corner, 0.5 * pi, pi);
    context.close_path();
    let _ = context.stroke();
}
