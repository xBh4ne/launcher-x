// SPDX-License-Identifier: GPL-3.0-or-later

//! Grid tiles.
//!
//! Widget construction is kept out of the main window module: it only depends
//! on the game data, the shared `Ui` state and the existing handles, which also
//! makes the layout code easier to navigate.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use adw::prelude::*;

use launcherx_core::i18n;
use launcherx_core::model::Game;

use crate::app::{TileHandle, Ui};
use crate::cursors;
use crate::dialogs;
use crate::jobs::CoverTarget;

pub(crate) fn make_tile(ui: &Rc<Ui>, game: &Game) -> gtk::FlowBoxChild {
    let (width, height) = cover_dims(ui);
    let lang = ui.lang();
    let button = gtk::Button::builder()
        .css_classes(["card"])
        .tooltip_text(i18n::tr(lang, "tile_tooltip"))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .build();
    button.set_widget_name(&game.id);

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .build();

    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .width_request(width)
        .height_request(height)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["grid-cover"])
        .build();
    // Scales with the cover: a fixed 32 px glyph was a dot on a large tile.
    let placeholder = gtk::Image::builder()
        .icon_name("input-gaming-symbolic")
        .pixel_size((width.min(height) / 3).clamp(28, 96))
        .width_request(width)
        .height_request(height)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["grid-cover"])
        .build();
    let play_icon = gtk::Image::builder()
        .icon_name("media-playback-start-symbolic")
        .pixel_size(56)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["hover-play"])
        .build();
    let hover = gtk::Box::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["hover-overlay"])
        .build();

    // Full-cover state overlay: tinted background + centered label/spinner.
    let tint = gtk::Box::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .build();
    let status_label = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["status-label"])
        .build();
    let status_spinner = gtk::Spinner::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["status-spinner"])
        .build();
    let status_overlay = gtk::Overlay::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["status-overlay"])
        .child(&tint)
        .build();
    status_overlay.add_overlay(&status_label);
    status_overlay.add_overlay(&status_spinner);
    status_overlay.set_visible(false);

    let cover_stack = gtk::Overlay::builder().child(&picture).build();
    cover_stack.add_overlay(&placeholder);
    cover_stack.add_overlay(&hover);
    cover_stack.add_overlay(&play_icon);
    cover_stack.add_overlay(&status_overlay);
    // Show the placeholder only while no cover has been decoded; GtkPicture
    // loads static files asynchronously and reports the result via `paintable`.
    let placeholder_ref = placeholder.clone();
    picture.connect_paintable_notify(move |pic| {
        placeholder_ref.set_visible(pic.paintable().is_none());
    });
    box_.append(&cover_stack);

    // Name: padded container with a scrolling title that only moves when the
    // text does not fit inside the padded area.
    let name = gtk::Label::builder()
        .label(&game.name)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .css_classes(["dim-label"])
        .build();
    let name_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .propagate_natural_width(false)
        .child(&name)
        .build();
    let name_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .margin_top(4)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    name_box.append(&name_scroll);
    box_.append(&name_box);

    button.set_child(Some(&box_));

    // Marquee: scroll the title when it does not fit the tile.
    let marquee = Rc::new(RefCell::new(None::<glib::SourceId>));
    let name_weak = name.downgrade();
    let scroll_weak = name_scroll.downgrade();
    let motion = gtk::EventControllerMotion::new();
    {
        let marquee = marquee.clone();
        let scroll_weak = scroll_weak.clone();
        motion.connect_enter(move |_, _, _| {
            let (Some(name), Some(scroll)) = (name_weak.upgrade(), scroll_weak.upgrade()) else {
                return;
            };
            let range = (name.layout().pixel_size().0 - scroll.width()).max(0) as f64;
            if range > 2.0 {
                #[derive(Clone, Copy)]
                enum Phase {
                    Scrolling,
                    EndPause,
                    LoopPause,
                }
                const FRAME_MS: u64 = 33;
                const END_PAUSE_TICKS: u32 = 60; // ~2 s reading the end
                const LOOP_PAUSE_TICKS: u32 = 15; // ~0.5 s after the reset

                let phase = Rc::new(Cell::new(Phase::Scrolling));
                let ticks = Rc::new(Cell::new(0u32));
                let scroll_weak = scroll_weak.clone();
                let id = glib::timeout_add_local(Duration::from_millis(FRAME_MS), move || {
                    let Some(scroll) = scroll_weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let hadj = scroll.hadjustment();
                    let tick = ticks.get() + 1;
                    ticks.set(tick);
                    match phase.get() {
                        Phase::Scrolling => {
                            let next = hadj.value() + 1.0;
                            if next >= range {
                                hadj.set_value(range);
                                phase.set(Phase::EndPause);
                                ticks.set(0);
                            } else {
                                hadj.set_value(next);
                            }
                        }
                        Phase::EndPause => {
                            if tick >= END_PAUSE_TICKS {
                                hadj.set_value(0.0);
                                phase.set(Phase::LoopPause);
                                ticks.set(0);
                            }
                        }
                        Phase::LoopPause => {
                            if tick >= LOOP_PAUSE_TICKS {
                                phase.set(Phase::Scrolling);
                                ticks.set(0);
                            }
                        }
                    }
                    glib::ControlFlow::Continue
                });
                *marquee.borrow_mut() = Some(id);
            }
        });
    }
    {
        let marquee = marquee.clone();
        motion.connect_leave(move |_| {
            if let Some(id) = marquee.borrow_mut().take() {
                id.remove();
            }
            if let Some(scroll) = scroll_weak.upgrade() {
                scroll.hadjustment().set_value(0.0);
            }
        });
    }
    button.add_controller(motion);

    // A legacy controller in the capture phase sees the raw button press
    // before GtkButton/GtkListBoxRow consume it, so mouse actions are reliable.
    let controller = gtk::EventControllerLegacy::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let press_ui = ui.clone();
    let press_id = game.id.clone();
    controller.connect_event(move |_, event| {
        if event.event_type() == gtk::gdk::EventType::ButtonPress
            && let Some(button) = event.downcast_ref::<gtk::gdk::ButtonEvent>()
        {
            match button.button() {
                1 => {
                    tracing::info!("tile left-click: launching {press_id}");
                    press_ui.launch_game(&press_id);
                    return glib::Propagation::Stop;
                }
                3 => {
                    tracing::info!("tile right-click: editing {press_id}");
                    dialogs::open_editor(press_ui.clone(), &press_id);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        glib::Propagation::Proceed
    });
    button.add_controller(controller);

    // Single clamp like Cartridges: no visible nested container on hover.
    let clamp = adw::Clamp::builder()
        .child(&button)
        .maximum_size(width)
        .build();
    clamp.set_unit(adw::LengthUnit::Px);

    let child = gtk::FlowBoxChild::new();
    child.set_widget_name(&game.id);
    child.set_child(Some(&clamp));

    // Keep a handle so a single game can be refreshed without rebuilding the
    // whole grid (which would re-decode every cover).
    ui.tiles.borrow_mut().insert(
        game.id.clone(),
        TileHandle {
            child: child.clone(),
            picture,
            placeholder: placeholder.clone(),
            name: name.clone(),
            status_overlay: status_overlay.clone(),
            status_label: status_label.clone(),
            status_spinner: status_spinner.clone(),
            status_fade: Rc::new(RefCell::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            cover_path: RefCell::new(None),
            animated: Cell::new(false),
            animating: Cell::new(false),
        },
    );
    ui.enqueue_cover(CoverTarget::Grid(game.id.clone()), game);
    cursors::apply_tree(&child);
    child
}

/// Cover dimensions in the grid. The column count and the window width decide
/// them; before the first allocation a sensible fallback keeps startup cheap.
pub(crate) fn cover_dims(ui: &Ui) -> (i32, i32) {
    let current = ui.tile_size.get();
    if current.0 > 0 {
        return current;
    }
    let columns = crate::app::shared_columns(ui.state.borrow().settings.columns).max(1) as f64;
    let available = (ui.window.width().max(640) - 200) as f64;
    let width = ((available - (columns - 1.0) * 14.0) / columns).max(90.0);
    (width.round() as i32, (width * 1.5).round() as i32)
}

/// Picks an icon name, falling back when it is missing from the icon theme.
pub(crate) fn icon_name(preferred: &str, fallback: &str) -> String {
    // Must be the same instance that register_icon_paths() configured.
    let found = gtk::gdk::Display::default()
        .map(|display| gtk::IconTheme::for_display(&display).has_icon(preferred))
        .unwrap_or(false);
    if found {
        preferred.to_string()
    } else {
        if preferred.ends_with("-symbolic") {
            if fallback == preferred {
                tracing::warn!("icon '{preferred}' not found in the icon theme");
            } else {
                tracing::warn!("icon '{preferred}' not found, using '{fallback}' instead");
            }
        }
        fallback.to_string()
    }
}
