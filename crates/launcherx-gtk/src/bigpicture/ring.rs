// SPDX-License-Identifier: GPL-3.0-or-later

//! Rotating PS5ish focus ring.
//!
//! The reference theme draws a 3 px rounded border with a slowly rotating
//! three-stop gradient (`BorderDark -> BorderLight -> BorderBright`). GTK CSS
//! cannot rotate a gradient, so the ring is painted with Cairo and stepped from
//! a timer. The rotating gradient and timings come from the vendored theme:
//! `third_party/ps5ish/source/DerivedStyles/ListGameItemStyle.xaml`
//! (`AnimatedCoverBrush`) and `source/Constants.xaml`; the stroke itself is
//! thinner than the reference so the launcher keeps a lighter look.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;

use super::layers::stop_animation;

const STROKE: f64 = 1.75;
/// 359° in 4 s, infinite (theme storyboard).
const SPIN: Duration = Duration::from_millis(4000);
const FRAME: Duration = Duration::from_millis(33);
/// Opacity 0 -> 1 in 300 ms, beginning after 100 ms (theme storyboard).
const FADE_DELAY: Duration = Duration::from_millis(100);
const FADE_IN: u32 = 300;

/// Focus ring colours, straight from `source/Constants.xaml`.
const DARK: (f64, f64, f64) = (
    0x2a as f64 / 255.0,
    0x30 as f64 / 255.0,
    0x39 as f64 / 255.0,
);
const LIGHT: (f64, f64, f64) = (
    0xa2 as f64 / 255.0,
    0x89 as f64 / 255.0,
    0x9d as f64 / 255.0,
);
const BRIGHT: (f64, f64, f64) = (
    0xdb as f64 / 255.0,
    0xbd as f64 / 255.0,
    0xa1 as f64 / 255.0,
);

pub(crate) struct SelectionRing {
    pub(crate) area: gtk::DrawingArea,
    angle: Rc<Cell<f64>>,
    active: Cell<bool>,
    spin_token: Cell<u64>,
    delay_token: Cell<u64>,
    fade: Rc<RefCell<Option<adw::TimedAnimation>>>,
}

impl SelectionRing {
    pub(crate) fn new(radius: f64) -> Self {
        let angle = Rc::new(Cell::new(0.0));
        let radius_cell = Rc::new(Cell::new(radius));
        let area = gtk::DrawingArea::builder()
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .overflow(gtk::Overflow::Visible)
            .visible(false)
            .css_classes(["bp-ring-area"])
            .build();
        {
            let angle = angle.clone();
            let radius = radius_cell.clone();
            area.set_draw_func(move |_area, context, width, height| {
                draw_ring(context, width, height, radius.get(), angle.get());
            });
        }
        Self {
            area,
            angle,
            active: Cell::new(false),
            spin_token: Cell::new(0),
            delay_token: Cell::new(0),
            fade: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn set_selected(&self, selected: bool) {
        if selected == self.active.get() {
            return;
        }
        self.active.set(selected);
        if selected {
            self.area.set_visible(true);
            self.area.set_opacity(0.0);
            self.start_spin();
            let token = self.delay_token.get() + 1;
            self.delay_token.set(token);
            let delay_token = self.delay_token.clone();
            let fade = self.fade.clone();
            let weak = self.area.downgrade();
            glib::timeout_add_local_once(FADE_DELAY, move || {
                if delay_token.get() != token {
                    return;
                }
                let Some(area) = weak.upgrade() else {
                    return;
                };
                if !area.is_visible() {
                    return;
                }
                let weak = area.downgrade();
                let target = adw::CallbackAnimationTarget::new(move |value| {
                    if let Some(area) = weak.upgrade() {
                        area.set_opacity(value);
                    }
                });
                let animation = adw::TimedAnimation::new(&area, 0.0, 1.0, FADE_IN, target);
                animation.play();
                *fade.borrow_mut() = Some(animation);
            });
        } else {
            self.delay_token.set(self.delay_token.get() + 1);
            stop_animation(&self.fade);
            self.area.set_opacity(0.0);
            self.area.set_visible(false);
        }
    }

    pub(crate) fn set_size(&self, width: i32, height: i32) {
        self.area.set_size_request(width.max(1), height.max(1));
    }

    fn start_spin(&self) {
        // Starting also invalidates a previous timer; a token is safer than
        // removing a source that may already have finished on its own.
        let token = self.spin_token.get() + 1;
        self.spin_token.set(token);
        let angle = self.angle.clone();
        let area = self.area.downgrade();
        let spin_token = self.spin_token.clone();
        let step = FRAME.as_secs_f64() / SPIN.as_secs_f64() * (359.0 / 360.0);
        glib::timeout_add_local(FRAME, move || {
            if spin_token.get() != token {
                return glib::ControlFlow::Break;
            }
            let Some(area) = area.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !area.is_visible() {
                return glib::ControlFlow::Break;
            }
            angle.set((angle.get() + step) % 1.0);
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    }
}

fn draw_ring(context: &gtk::cairo::Context, width: i32, height: i32, radius: f64, rotation: f64) {
    let width = width as f64;
    let height = height as f64;
    if width < 4.0 || height < 4.0 {
        return;
    }
    let half = STROKE / 2.0;
    let left = half;
    let top = half;
    let right = width - half;
    let bottom = height - half;
    let corner = (radius - half)
        .max(0.5)
        .min((right - left).min(bottom - top) / 2.0);
    let center_x = width / 2.0;
    let center_y = height / 2.0;

    // Sample the rounded-rectangle perimeter. Adjacent arc endpoints form the
    // four straight edges, so one pass covers the whole ring.
    const PER_CORNER: usize = 32;
    let corners = [
        (
            left + corner,
            top + corner,
            std::f64::consts::PI,
            1.5 * std::f64::consts::PI,
        ),
        (
            right - corner,
            top + corner,
            -std::f64::consts::FRAC_PI_2,
            0.0,
        ),
        (
            right - corner,
            bottom - corner,
            0.0,
            std::f64::consts::FRAC_PI_2,
        ),
        (
            left + corner,
            bottom - corner,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        ),
    ];
    let mut points = Vec::with_capacity(PER_CORNER * 4 + 5);
    for (cx, cy, from, to) in corners {
        for step in 0..=PER_CORNER {
            let angle = from + (to - from) * step as f64 / PER_CORNER as f64;
            points.push((cx + corner * angle.cos(), cy + corner * angle.sin()));
        }
    }
    if let Some(first) = points.first().copied() {
        points.push(first);
    }

    context.set_line_width(STROKE);
    context.set_line_cap(gtk::cairo::LineCap::Round);
    for pair in points.windows(2) {
        let (ax, ay) = pair[0];
        let (bx, by) = pair[1];
        let mx = (ax + bx) / 2.0;
        let my = (ay + by) / 2.0;
        let angle = (my - center_y).atan2(mx - center_x) / std::f64::consts::TAU;
        let position = (angle - rotation).rem_euclid(1.0);
        let (red, green, blue) = ramp(position);
        context.set_source_rgb(red, green, blue);
        context.move_to(ax, ay);
        context.line_to(bx, by);
        let _ = context.stroke();
    }
}

/// Three-stop ramp from the theme, repeated at 100%.
fn ramp(position: f64) -> (f64, f64, f64) {
    const STOPS: [(f64, (f64, f64, f64)); 4] =
        [(0.0, DARK), (0.40, LIGHT), (0.70, BRIGHT), (1.0, DARK)];
    for window in STOPS.windows(2) {
        let (start, from) = window[0];
        let (end, to) = window[1];
        if position <= end {
            let t = ((position - start) / (end - start)).clamp(0.0, 1.0);
            return (
                from.0 + (to.0 - from.0) * t,
                from.1 + (to.1 - from.1) * t,
                from.2 + (to.2 - from.2) * t,
            );
        }
    }
    DARK
}
