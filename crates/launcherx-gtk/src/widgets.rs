// SPDX-License-Identifier: GPL-3.0-or-later

//! Grid tiles and list rows.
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
use launcherx_core::model::{Game, Source};

use crate::app::{ListRowHandle, TileHandle, Ui};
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
    let placeholder = gtk::Image::builder()
        .icon_name("input-gaming-symbolic")
        .icon_size(gtk::IconSize::Large)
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

pub(crate) fn make_row(ui: &Rc<Ui>, game: &Game) -> gtk::ListBoxRow {
    let lang = ui.lang();
    let (tw, th) = list_thumb_dims();
    let row = gtk::ListBoxRow::builder()
        .activatable(false)
        .css_classes(["game-row"])
        .build();
    row.set_widget_name(&game.id);

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();

    // Fixed 2:3 cover slot. AdwClamp caps *both* the minimum and the natural
    // width at tw: a plain GtkBox inherits the image's natural size, which made
    // square/odd covers allocate a wider slot and shifted every title.
    let cover_slot = adw::Clamp::builder()
        .maximum_size(tw)
        .width_request(tw)
        .height_request(th)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .css_classes(["game-row-cover"])
        .build();
    cover_slot.set_unit(adw::LengthUnit::Px);
    cover_slot.set_overflow(gtk::Overflow::Hidden);

    let spinner = gtk::Spinner::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["game-row-spinner"])
        .build();
    spinner.start();
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .can_shrink(true)
        .hexpand(false)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .build();
    let placeholder = gtk::Box::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .css_classes(["game-row-placeholder"])
        .build();
    let ph_icon = gtk::Image::builder()
        .icon_name("input-gaming-symbolic")
        .pixel_size((th / 3).max(16))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    placeholder.append(&ph_icon);
    let cover_stack = gtk::Stack::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(true)
        .vexpand(true)
        .build();
    cover_stack.add_named(&spinner, Some("loading"));
    cover_stack.add_named(&picture, Some("image"));
    cover_stack.add_named(&placeholder, Some("placeholder"));
    cover_slot.set_child(Some(&cover_stack));
    box_.append(&cover_slot);

    // The list view has no row-wide click handler: only the cover and the
    // explicit action buttons react. This lets the play/edit buttons work and
    // prevents a click on "edit" from launching the game.
    cover_slot.set_cursor_from_name(Some("pointer"));
    let cover_controller = gtk::EventControllerLegacy::new();
    cover_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let cover_ui = ui.clone();
    let cover_id = game.id.clone();
    cover_controller.connect_event(move |_, event| {
        if event.event_type() == gtk::gdk::EventType::ButtonPress
            && let Some(button) = event.downcast_ref::<gtk::gdk::ButtonEvent>()
        {
            match button.button() {
                1 => {
                    tracing::info!("list cover left-click: launching {cover_id}");
                    cover_ui.launch_game(&cover_id);
                    return glib::Propagation::Stop;
                }
                3 => {
                    tracing::info!("list cover right-click: editing {cover_id}");
                    dialogs::open_editor(cover_ui.clone(), &cover_id);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        glib::Propagation::Proceed
    });
    cover_slot.add_controller(cover_controller);

    // The cover is loaded by the thumbnail queue; the stack shows a spinner
    // until the first image or frame is available.
    cover_stack.set_visible_child_name("loading");
    let stack_weak = cover_stack.downgrade();
    picture.connect_paintable_notify(move |pic| {
        let Some(stack) = stack_weak.upgrade() else {
            return;
        };
        let page = if pic.paintable().is_some() {
            "image"
        } else {
            "placeholder"
        };
        stack.set_visible_child_name(page);
    });
    // Safety net: never leave a row stuck on the spinner.
    let stack_weak = cover_stack.downgrade();
    let pic_weak = picture.downgrade();
    glib::timeout_add_local_once(Duration::from_secs(2), move || {
        if let (Some(stack), Some(pic)) = (stack_weak.upgrade(), pic_weak.upgrade()) {
            let page = if pic.paintable().is_some() {
                "image"
            } else {
                "placeholder"
            };
            stack.set_visible_child_name(page);
        }
    });

    let labels = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .build();
    let title = gtk::Label::builder()
        .label(&game.name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .lines(1)
        .css_classes(["game-row-title", "title-4"])
        .build();
    let meta = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let store_icon = gtk::Image::builder()
        .icon_name(source_icon(game.source))
        .pixel_size(14)
        .valign(gtk::Align::Center)
        .css_classes(["game-row-store-icon"])
        .build();
    let subtitle = gtk::Label::builder()
        .label(game.source.label())
        .xalign(0.0)
        .css_classes(["game-row-subtitle", "caption", "dim-label"])
        .build();
    meta.append(&store_icon);
    meta.append(&subtitle);
    labels.append(&title);
    labels.append(&meta);
    box_.append(&labels);

    let actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::End)
        .hexpand(false)
        .valign(gtk::Align::Center)
        .css_classes(["game-row-actions"])
        .build();
    let play = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .tooltip_text(i18n::tr(lang, "play"))
        .width_request(36)
        .height_request(36)
        .css_classes(["circular", "suggested-action"])
        .valign(gtk::Align::Center)
        .build();
    let play_ui = ui.clone();
    let play_id = game.id.clone();
    play.connect_clicked(move |_| play_ui.launch_game(&play_id));
    let edit = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(i18n::tr(lang, "edit_game"))
        .width_request(36)
        .height_request(36)
        .css_classes(["flat", "circular"])
        .valign(gtk::Align::Center)
        .build();
    let edit_ui = ui.clone();
    let edit_id = game.id.clone();
    edit.connect_clicked(move |_| dialogs::open_editor(edit_ui.clone(), &edit_id));
    actions.append(&play);
    actions.append(&edit);
    box_.append(&actions);

    let clamp = adw::Clamp::builder()
        .child(&box_)
        .maximum_size(900)
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .build();
    clamp.set_unit(adw::LengthUnit::Px);
    row.set_child(Some(&clamp));
    ui.list_rows.borrow_mut().insert(
        game.id.clone(),
        ListRowHandle {
            row: row.clone(),
            picture,
            stack: cover_stack,
            title,
            subtitle,
            store_icon,
            generation: Arc::new(AtomicU64::new(0)),
            cover_path: RefCell::new(None),
            animated: Cell::new(false),
            animating: Cell::new(false),
        },
    );
    ui.enqueue_cover(CoverTarget::List(game.id.clone()), game);
    cursors::apply_tree(&row);
    row
}

/// Cover dimensions in the grid, scaled by the user preference.
pub(crate) fn cover_dims(ui: &Ui) -> (i32, i32) {
    let scale = ui.state.borrow().settings.cover_scale.clamp(0.6, 1.6);
    (
        (180.0 * scale).round() as i32,
        (270.0 * scale).round() as i32,
    )
}

/// Thumbnail dimensions in the list view.
///
/// The list has its own fixed multiplier and deliberately ignores the grid
/// cover-size preference: list covers stay large and readable even when the
/// user shrinks the grid.
pub(crate) fn list_thumb_dims() -> (i32, i32) {
    const LIST_COVER_MULTIPLIER: f64 = 2.0;
    (
        (56.0 * LIST_COVER_MULTIPLIER).round() as i32,
        (84.0 * LIST_COVER_MULTIPLIER).round() as i32,
    )
}

/// Symbolic/icon name for a game source (used in the list view chip).
pub(crate) fn source_icon(source: Source) -> &'static str {
    match source {
        Source::Steam => "steam-symbolic",
        Source::Epic => "EpicGamesLauncher",
        Source::Local => "folder-symbolic",
    }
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
