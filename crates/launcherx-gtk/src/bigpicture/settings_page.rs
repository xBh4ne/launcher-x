// SPDX-License-Identifier: GPL-3.0-or-later

//! Big Picture preferences: a small subset of the global settings plus the
//! controller status. Every row writes through the shared `Settings` object and
//! the same debounced persistence used by the desktop dialogs.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use launcherx_core::i18n::{self, Lang};

use crate::gamepad::Direction;

use super::BigPicture;

pub(crate) struct SettingsPage {
    pub(crate) page: gtk::Box,
    auto_start: gtk::Switch,
    dynamic: gtk::Switch,
    reduce: gtk::Switch,
    dim: gtk::Scale,
    cover_scale: gtk::Scale,
    recent: adw::SpinRow,
    controller_row: adw::ActionRow,
    open_preferences: gtk::Button,
    controls: Vec<gtk::Widget>,
    focus_index: Rc<Cell<usize>>,
    loading: Rc<Cell<bool>>,
    controller_text: std::cell::RefCell<String>,
}

impl SettingsPage {
    pub(crate) fn new(lang: Lang) -> Self {
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["bp-settings"])
            .build();
        let preferences = adw::PreferencesPage::builder()
            .hexpand(true)
            .vexpand(true)
            .build();

        let group = adw::PreferencesGroup::builder()
            .title(i18n::tr(lang, "big_picture"))
            .build();
        let auto_start = switch_row(
            &group,
            i18n::tr(lang, "bp_auto_start"),
            i18n::tr(lang, "bp_auto_start_sub"),
            false,
        );
        let dynamic = switch_row(
            &group,
            i18n::tr(lang, "bp_dynamic_background"),
            i18n::tr(lang, "bp_dynamic_background_sub"),
            true,
        );
        let dim = scale_row(
            &group,
            i18n::tr(lang, "bp_background_dim"),
            i18n::tr(lang, "bp_background_dim_sub"),
            0.2,
            0.95,
            0.01,
            0.62,
        );
        let reduce = switch_row(
            &group,
            i18n::tr(lang, "bp_reduce_motion"),
            i18n::tr(lang, "bp_reduce_motion_sub"),
            false,
        );
        let cover_scale = scale_row(
            &group,
            i18n::tr(lang, "bp_cover_scale"),
            i18n::tr(lang, "bp_cover_scale_sub"),
            0.7,
            1.5,
            0.01,
            1.0,
        );
        let recent = adw::SpinRow::with_range(4.0, 24.0, 1.0);
        recent.set_title(i18n::tr(lang, "bp_recent_count"));
        recent.set_subtitle(i18n::tr(lang, "bp_recent_count_sub"));
        recent.set_value(10.0);
        group.add(&recent);
        preferences.add(&group);

        let controller_group = adw::PreferencesGroup::builder()
            .title(i18n::tr(lang, "bp_controller"))
            .build();
        let controller_row = adw::ActionRow::builder()
            .title(i18n::tr(lang, "bp_controller"))
            .subtitle(i18n::tr(lang, "bp_no_controller"))
            .build();
        controller_row.set_subtitle_lines(2);
        controller_group.add(&controller_row);
        let mapping = adw::ActionRow::builder()
            .title(i18n::tr(lang, "bp_controller_mapping"))
            .subtitle(i18n::tr(lang, "bp_controller_mapping_desc"))
            .build();
        mapping.set_subtitle_lines(3);
        controller_group.add(&mapping);
        preferences.add(&controller_group);

        let app_group = adw::PreferencesGroup::builder()
            .title(i18n::tr(lang, "preferences"))
            .build();
        let preferences_row = adw::ActionRow::builder()
            .title(i18n::tr(lang, "bp_open_preferences"))
            .build();
        let open = gtk::Button::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text(i18n::tr(lang, "bp_open_preferences"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        preferences_row.add_suffix(&open);
        preferences_row.set_activatable_widget(Some(&open));
        app_group.add(&preferences_row);
        preferences.add(&app_group);
        page.append(&preferences);

        // Explicit order for D-pad navigation: spatial focus traversal in a
        // preferences page jumped over sliders and made "A" toggle the wrong
        // row.
        let controls: Vec<gtk::Widget> = vec![
            auto_start.clone().upcast(),
            dynamic.clone().upcast(),
            dim.clone().upcast(),
            reduce.clone().upcast(),
            cover_scale.clone().upcast(),
            recent.clone().upcast(),
            open.clone().upcast(),
        ];

        Self {
            page,
            auto_start,
            dynamic,
            reduce,
            dim,
            cover_scale,
            recent,
            controller_row,
            open_preferences: open,
            controls,
            focus_index: Rc::new(Cell::new(0)),
            loading: Rc::new(Cell::new(false)),
            controller_text: std::cell::RefCell::new(String::new()),
        }
    }

    pub(crate) fn connect(&self, bp: &Rc<BigPicture>) {
        {
            let weak = Rc::downgrade(bp);
            let loading = self.loading.clone();
            self.auto_start.connect_active_notify(move |switch| {
                if loading.get() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                let desired = switch.is_active();
                if bp.ui.state.borrow().settings.big_picture_auto_start == desired {
                    return;
                }
                bp.ui.state.borrow_mut().settings.big_picture_auto_start = desired;
                bp.ui.schedule_save_settings();
            });
        }
        {
            let weak = Rc::downgrade(bp);
            let loading = self.loading.clone();
            self.dynamic.connect_active_notify(move |switch| {
                if loading.get() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                let desired = switch.is_active();
                if bp.ui.state.borrow().settings.big_picture_dynamic_background == desired {
                    return;
                }
                bp.ui
                    .state
                    .borrow_mut()
                    .settings
                    .big_picture_dynamic_background = desired;
                bp.ui.schedule_save_settings();
                if desired {
                    bp.refresh_background();
                    bp.refresh_hero_for_selection();
                } else {
                    bp.clear_background();
                }
                bp.apply_visual_settings();
            });
        }
        {
            let weak = Rc::downgrade(bp);
            let loading = self.loading.clone();
            self.reduce.connect_active_notify(move |switch| {
                if loading.get() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                let desired = switch.is_active();
                if bp.ui.state.borrow().settings.big_picture_reduce_motion == desired {
                    return;
                }
                bp.ui.state.borrow_mut().settings.big_picture_reduce_motion = desired;
                bp.ui.schedule_save_settings();
                bp.apply_visual_settings();
            });
        }
        {
            let weak = Rc::downgrade(bp);
            let loading = self.loading.clone();
            self.dim.connect_value_changed(move |scale| {
                if loading.get() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                bp.ui.state.borrow_mut().settings.big_picture_background_dim = scale.value();
                bp.ui.schedule_save_settings();
                bp.apply_visual_settings();
            });
        }
        {
            let weak = Rc::downgrade(bp);
            let loading = self.loading.clone();
            self.cover_scale.connect_value_changed(move |scale| {
                if loading.get() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                bp.ui.state.borrow_mut().settings.big_picture_cover_scale = scale.value();
                bp.ui.schedule_save_settings();
                bp.schedule_relayout();
            });
        }
        {
            let weak = Rc::downgrade(bp);
            let loading = self.loading.clone();
            self.recent.connect_value_notify(move |row| {
                if loading.get() {
                    return;
                }
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                bp.ui.state.borrow_mut().settings.big_picture_recent_count =
                    row.value().round() as usize;
                bp.ui.schedule_save_settings();
                bp.home.mark_dirty();
                if bp.screen.get() == super::Screen::Home {
                    bp.home.rebuild(&bp);
                }
            });
        }
        {
            let weak = Rc::downgrade(bp);
            self.open_preferences.connect_clicked(move |_| {
                if let Some(bp) = weak.upgrade() {
                    crate::dialogs::open_settings(bp.ui.clone());
                }
            });
        }
        for (index, control) in self.controls.iter().enumerate() {
            let cell = self.focus_index.clone();
            control.connect_notify_local(Some("has-focus"), move |control, _| {
                if control.has_focus() {
                    cell.set(index);
                }
            });
        }
    }

    pub(crate) fn refresh(&self, bp: &Rc<BigPicture>) {
        let (auto_start, dynamic, reduce, dim, cover_scale, recent) = {
            let state = bp.ui.state.borrow();
            let settings = &state.settings;
            (
                settings.big_picture_auto_start,
                settings.big_picture_dynamic_background,
                settings.big_picture_reduce_motion,
                settings.big_picture_background_dim,
                settings.big_picture_cover_scale,
                settings.big_picture_recent_count,
            )
        };
        self.loading.set(true);
        self.auto_start.set_active(auto_start);
        self.dynamic.set_active(dynamic);
        self.reduce.set_active(reduce);
        self.dim.set_value(dim);
        self.cover_scale.set_value(cover_scale);
        self.recent.set_value(recent as f64);
        self.loading.set(false);
        self.set_controller_status(&bp.controller_status());
    }

    pub(crate) fn set_controller_status(&self, text: &str) {
        if self.controller_text.borrow().as_str() == text {
            return;
        }
        *self.controller_text.borrow_mut() = text.to_string();
        self.controller_row.set_subtitle(text);
    }

    pub(crate) fn focus_first(&self) {
        self.focus_index.set(0);
        self.auto_start.grab_focus();
    }

    fn current_index(&self, bp: &Rc<BigPicture>) -> usize {
        let focus = gtk::prelude::RootExt::focus(&bp.ui.window);
        self.controls
            .iter()
            .position(|control| {
                focus
                    .as_ref()
                    .is_some_and(|focus| focus == control || focus.is_ancestor(control))
            })
            .unwrap_or(self.focus_index.get())
            .min(self.controls.len().saturating_sub(1))
    }

    pub(crate) fn navigate(&self, bp: &Rc<BigPicture>, direction: Direction) {
        if self.controls.is_empty() {
            return;
        }
        let focus = gtk::prelude::RootExt::focus(&bp.ui.window);
        let index = self.current_index(bp);
        match direction {
            Direction::Up | Direction::Down => {
                let next = if direction == Direction::Up {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(self.controls.len() - 1)
                };
                self.focus_index.set(next);
                self.controls[next].grab_focus();
            }
            Direction::Left | Direction::Right => {
                if let Some(focus) = focus {
                    if let Some(scale) = focus.downcast_ref::<gtk::Scale>() {
                        let step = if direction == Direction::Left {
                            -0.02
                        } else {
                            0.02
                        };
                        scale.set_value(scale.value() + step);
                    } else if focus == self.recent.clone().upcast::<gtk::Widget>()
                        || focus.is_ancestor(&self.recent)
                    {
                        let step = if direction == Direction::Left {
                            -1.0
                        } else {
                            1.0
                        };
                        self.recent.set_value(self.recent.value() + step);
                    } else if let Some(spin) = focus.downcast_ref::<gtk::SpinButton>() {
                        let step = if direction == Direction::Left {
                            -1.0
                        } else {
                            1.0
                        };
                        spin.set_value(spin.value() + step);
                    }
                }
            }
        }
    }

    pub(crate) fn activate_focused(&self, bp: &Rc<BigPicture>) {
        if let Some(focus) = gtk::prelude::RootExt::focus(&bp.ui.window) {
            if let Some(switch) = focus.downcast_ref::<gtk::Switch>() {
                switch.set_active(!switch.is_active());
                return;
            }
            focus.activate();
        }
    }
}

fn switch_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    active: bool,
) -> gtk::Switch {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let switch = gtk::Switch::builder()
        .active(active)
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&switch);
    row.set_activatable_widget(Some(&switch));
    group.add(&row);
    switch
}

fn scale_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    min: f64,
    max: f64,
    step: f64,
    value: f64,
) -> gtk::Scale {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    scale.set_value(value);
    scale.set_draw_value(false);
    scale.set_size_request(180, -1);
    scale.set_valign(gtk::Align::Center);
    row.add_suffix(&scale);
    group.add(&row);
    scale
}
