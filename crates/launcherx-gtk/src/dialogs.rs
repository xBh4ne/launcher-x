// SPDX-License-Identifier: GPL-3.0-or-later

//! Game editor, cover picker and preferences dialogs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;

use launcherx_core::covers;
use launcherx_core::executables::{self, ExecutableCandidate, ExecutableSelection};
use launcherx_core::i18n::{self, Lang};
use launcherx_core::import::local as local_import;
use launcherx_core::info::{self, Attention, InfoView};
use launcherx_core::model::{Game, LaunchMode, meta};
use launcherx_core::paths::AppDirs;
use launcherx_core::proton::ProtonInstallation;
use launcherx_core::providers::{self, CoverCandidate, ProviderConfig, ProviderKind};
use launcherx_core::settings::{self, CoverType};
use launcherx_core::sgdb::{Grid, GridType, SgdbClient};
use launcherx_core::util;
use launcherx_core::winetricks;

use crate::animated;
use crate::app::{GameStatus, Ui};
use crate::cursors;
use crate::jobs::Job;

fn persist(ui: &Rc<Ui>) {
    // Coalesced: text fields and the cover slider fire many changes per second.
    ui.schedule_save_settings();
}

/// Whether a name/search-title edit should start a new automatic cover search.
fn cover_refresh_due(name_changed: bool, search_changed: bool, independent_search: bool) -> bool {
    search_changed || (name_changed && !independent_search)
}

/// A preferences row with a visible description and an editable value.
fn described_entry(
    title: &str,
    description: &str,
    text: &str,
    placeholder: &str,
) -> (adw::ActionRow, gtk::Entry) {
    let entry = gtk::Entry::builder()
        .text(text)
        .placeholder_text(placeholder)
        .hexpand(true)
        .width_request(260)
        .valign(gtk::Align::Center)
        .build();
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(description)
        .build();
    row.add_suffix(&entry);
    (row, entry)
}

/// A preferences row with an editable value and no description: used where the
/// title already says everything.
fn plain_entry(title: &str, text: &str, placeholder: &str) -> (adw::ActionRow, gtk::Entry) {
    let entry = gtk::Entry::builder()
        .text(text)
        .placeholder_text(placeholder)
        .hexpand(true)
        .width_request(260)
        .valign(gtk::Align::Center)
        .build();
    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(&entry);
    (row, entry)
}

fn action_row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build()
}

fn combo_row(title: &str, options: &[&str], selected: u32) -> adw::ComboRow {
    let list = gtk::StringList::new(options);
    adw::ComboRow::builder()
        .title(title)
        .model(&list)
        .selected(selected)
        .build()
}

fn path_button(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .valign(gtk::Align::Center)
        .build()
}

fn file_chooser(ui: Rc<Ui>, title: &str, folder: bool, callback: impl Fn(PathBuf) + 'static) {
    let dialog = gtk::FileDialog::builder().title(title).modal(true).build();
    let callback = Rc::new(callback);
    let parent = ui.window.clone();
    if folder {
        dialog.select_folder(Some(&parent), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result
                && let Some(path) = file.path()
            {
                callback(path);
            }
        });
    } else {
        dialog.open(Some(&parent), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result
                && let Some(path) = file.path()
            {
                callback(path);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Executable selection
// ---------------------------------------------------------------------------

pub fn prompt_executable_choice(ui: Rc<Ui>, game_id: &str, on_done: impl Fn() + 'static) {
    let (game, root, lang) = {
        let state = ui.state.borrow();
        let Some(game) = state.library.game(game_id).cloned() else {
            return;
        };
        let root = game.meta_path(meta::ROOT).or_else(|| game.location());
        let lang = i18n::resolve(state.settings.language.as_deref());
        (game, root, lang)
    };
    let mut candidates = local_import::candidates_from_meta(&game);
    if candidates.is_empty()
        && let Some(root) = root.as_ref()
    {
        candidates = executables::find_executables(root);
    }
    if candidates.len() <= 1 {
        if let Some(candidate) = candidates.pop() {
            apply_executable_to_library(&ui, game_id, &candidate, root.as_deref());
        }
        on_done();
        return;
    }
    let ui_for_select = ui.clone();
    let id = game_id.to_string();
    let root_for_select = root.clone();
    let on_done = Rc::new(on_done);
    let on_closed = on_done.clone();
    open_executable_dialog(
        ui.clone(),
        &game.name,
        root.as_deref(),
        candidates,
        lang,
        move |candidate| {
            apply_executable_to_library(
                &ui_for_select,
                &id,
                &candidate,
                root_for_select.as_deref(),
            );
        },
        move || on_closed(),
    );
}

fn apply_executable_to_library(
    ui: &Rc<Ui>,
    game_id: &str,
    candidate: &ExecutableCandidate,
    root: Option<&std::path::Path>,
) {
    let mut state = ui.state.borrow_mut();
    let Some(game) = state.library.game_mut(game_id) else {
        return;
    };
    let root = root
        .map(std::path::Path::to_path_buf)
        .or_else(|| game.meta_path(meta::ROOT))
        .or_else(|| candidate.path.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_default();
    local_import::apply_executable(game, &root, candidate);
    let _ = state.library.save();
    drop(state);
    ui.update_tile(game_id);
}

fn open_executable_dialog(
    ui: Rc<Ui>,
    game_name: &str,
    root: Option<&std::path::Path>,
    candidates: Vec<ExecutableCandidate>,
    lang: Lang,
    on_selected: impl Fn(ExecutableCandidate) + 'static,
    on_closed: impl Fn() + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title(i18n::tr(lang, "choose_executable"))
        .content_width(640)
        .content_height(520)
        .build();
    let header = adw::HeaderBar::new();
    let cancel = gtk::Button::with_label(i18n::tr(lang, "cancel"));
    header.pack_start(&cancel);
    let confirm = gtk::Button::with_label(i18n::tr(lang, "use_executable"));
    confirm.add_css_class("suggested-action");
    confirm.set_sensitive(false);
    header.pack_end(&confirm);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let explanation = gtk::Label::builder()
        .label(match lang {
            Lang::It => format!(
                "Per \"{game_name}\" sono stati trovati più eseguibili plausibili. Scegli quello che avvia il gioco. La scelta verrà salvata."
            ),
            Lang::En => format!(
                "Several plausible executables were found for \"{game_name}\". Choose the one that starts the game. The choice will be saved."
            ),
        })
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    content.append(&explanation);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["boxed-list"])
        .vexpand(true)
        .build();
    let selected: Rc<RefCell<Option<ExecutableCandidate>>> = Rc::new(RefCell::new(None));
    let candidate_map: Rc<HashMap<String, ExecutableCandidate>> = Rc::new(
        candidates
            .iter()
            .map(|candidate| (candidate.path.display().to_string(), candidate.clone()))
            .collect(),
    );
    for candidate in candidates {
        let subtitle = format!(
            "{} · {} · {}",
            candidate.relative_to(root.unwrap_or_else(|| std::path::Path::new(""))),
            human_size(candidate.size),
            candidate.kind.label()
        );
        let row = adw::ActionRow::builder()
            .title(candidate.display_name())
            .subtitle(subtitle)
            .activatable(true)
            .build();
        let icon = gtk::Image::from_icon_name("application-x-executable-symbolic");
        row.add_prefix(&icon);
        row.set_widget_name(&candidate.path.display().to_string());
        list.append(&row);
    }
    content.append(&list);
    {
        let selected = selected.clone();
        let confirm = confirm.clone();
        let candidate_map = candidate_map.clone();
        list.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                let path = row.widget_name().to_string();
                *selected.borrow_mut() = candidate_map.get(&path).cloned();
                confirm.set_sensitive(selected.borrow().is_some());
            }
        });
    }

    let toolbar = adw::ToolbarView::builder().build();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));

    let dialog_for_confirm = dialog.clone();
    let on_selected = Rc::new(on_selected);
    {
        let selected = selected.clone();
        let on_selected = on_selected.clone();
        confirm.connect_clicked(move |_| {
            if let Some(candidate) = selected.borrow().clone() {
                on_selected(candidate);
                dialog_for_confirm.close();
            }
        });
    }
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let on_closed = Rc::new(on_closed);
    dialog.connect_closed(move |_| on_closed());
    cursors::apply_on_map(&dialog);
    dialog.present(Some(&ui.window));
}

fn human_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    }
}

fn winetricks_preset_index(text: Option<&str>) -> u32 {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
        return 0;
    };
    winetricks::preset_for_text(text)
        .and_then(|preset| {
            winetricks::Preset::ALL
                .iter()
                .position(|item| *item == preset)
        })
        .map(|index| index as u32 + 1)
        .unwrap_or(5)
}

type EditorSave = Rc<dyn Fn()>;
type InfoRefresh = Rc<dyn Fn()>;
type InfoRefreshHolder = Rc<RefCell<Option<InfoRefresh>>>;

fn info_tile(lang: Lang, label: &str, value: &str, icon: &str) -> gtk::Box {
    let tile = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .css_classes(["app-info-tile"])
        .build();
    let icon_box = gtk::CenterBox::builder()
        .width_request(40)
        .height_request(40)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["app-info-icon"])
        .build();
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(20);
    image.set_halign(gtk::Align::Center);
    image.set_valign(gtk::Align::Center);
    icon_box.set_center_widget(Some(&image));

    let labels = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    let caption = gtk::Label::builder()
        .label(label)
        .xalign(0.0)
        .css_classes(["app-info-label"])
        .build();
    let value_label = gtk::Label::builder()
        .label(value)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(32)
        .css_classes(["app-info-value"])
        .build();
    value_label.set_tooltip_text(Some(value));
    labels.append(&caption);
    labels.append(&value_label);
    tile.append(&icon_box);
    tile.append(&labels);

    let accessible = i18n::fill(
        lang,
        "info_tile_a11y",
        &[("label", label), ("value", value)],
    );
    tile.set_accessible_role(gtk::AccessibleRole::Group);
    tile.update_property(&[gtk::accessible::Property::Label(&accessible)]);
    tile
}

fn online_fix_badge(lang: Lang) -> gtk::Box {
    let badge = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .css_classes(["app-info-badge"])
        .build();
    let icon = gtk::Image::from_icon_name("online-fix-symbolic");
    icon.set_pixel_size(16);
    icon.set_valign(gtk::Align::Center);
    badge.append(&icon);
    let label = gtk::Label::new(Some(i18n::tr(lang, "online_fix")));
    label.add_css_class("app-info-badge-label");
    badge.append(&label);
    badge.set_accessible_role(gtk::AccessibleRole::Status);
    let text = i18n::tr(lang, "online_fix");
    badge.update_property(&[gtk::accessible::Property::Label(text)]);
    badge
}

fn attention_banner(lang: Lang, attention: Attention, exe_pick: &gtk::Button) -> gtk::Box {
    let (message, action) = match attention {
        Attention::ExecutableMissing => (
            i18n::tr(lang, "info_executable_missing"),
            i18n::tr(lang, "info_choose"),
        ),
        Attention::PlatformUnknown => (
            i18n::tr(lang, "info_platform_unknown"),
            i18n::tr(lang, "info_configure"),
        ),
    };
    let banner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .css_classes(["app-info-attention"])
        .build();
    let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    icon.set_pixel_size(20);
    icon.set_valign(gtk::Align::Center);
    icon.add_css_class("app-info-attention-icon");
    let message_label = gtk::Label::builder()
        .label(message)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .css_classes(["app-info-attention-text"])
        .build();
    let button = gtk::Button::builder()
        .label(action)
        .valign(gtk::Align::Center)
        .css_classes(["app-info-action"])
        .build();
    let picker = exe_pick.clone();
    button.connect_clicked(move |_| picker.emit_clicked());
    banner.append(&icon);
    banner.append(&message_label);
    banner.append(&button);
    banner.set_accessible_role(gtk::AccessibleRole::Alert);
    banner.update_property(&[gtk::accessible::Property::Label(message)]);
    banner
}

fn fill_info_body(body: &gtk::Box, lang: Lang, view: &InfoView, exe_pick: &gtk::Button) {
    while let Some(child) = body.first_child() {
        body.remove(&child);
    }
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(3)
        .min_children_per_line(1)
        .column_spacing(32)
        .row_spacing(16)
        .homogeneous(false)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Start)
        .css_classes(["app-info-flow"])
        .build();
    flow.append(&info_tile(
        lang,
        i18n::tr(lang, "info_origin"),
        i18n::tr(lang, view.origin.i18n_key()),
        view.origin.icon_name(),
    ));
    if let Some(runtime) = view.runtime {
        let value = i18n::fill(
            lang,
            "info_runtime",
            &[
                ("system", i18n::tr(lang, runtime.system.i18n_key())),
                ("engine", i18n::tr(lang, runtime.engine.i18n_key())),
            ],
        );
        flow.append(&info_tile(
            lang,
            i18n::tr(lang, "info_execution"),
            &value,
            "computer-symbolic",
        ));
    }
    if view.online_fix {
        flow.append(&online_fix_badge(lang));
    }
    body.append(&flow);
    if let Some(attention) = view.attention {
        body.append(&attention_banner(lang, attention, exe_pick));
    }
}

fn find_text_label(widget: &gtk::Widget, text: &str) -> Option<gtk::Label> {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.label() == text
    {
        return Some(label.clone());
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        if let Some(found) = find_text_label(&next, text) {
            return Some(found);
        }
        child = next.next_sibling();
    }
    None
}

fn find_first_class(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if widget.css_classes().iter().any(|item| item == class) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        if let Some(found) = find_first_class(&next, class) {
            return Some(found);
        }
        child = next.next_sibling();
    }
    None
}

/// Libadwaita caps AdwPreferencesPage content at 600 px. Let both the per-game
/// editor and the global Preferences dialog use the full content width; the
/// CSS rules below then apply one consistent 16 px lateral gutter.
fn fill_preferences_page(widget: &gtk::Widget) {
    if let Some(clamp) = widget.downcast_ref::<adw::Clamp>() {
        clamp.set_maximum_size(1600);
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        fill_preferences_page(&next);
        child = next.next_sibling();
    }
}

pub fn open_editor(ui: Rc<Ui>, game_id: &str) {
    let started = std::time::Instant::now();
    let state = ui.state.borrow();
    let Some(game) = state.library.game(game_id).cloned() else {
        return;
    };
    let proton = state.proton.clone();
    let dirs = state.dirs.clone();
    let lang = i18n::resolve(state.settings.language.as_deref());
    drop(state);
    ui.pause_animations();

    let dialog = adw::PreferencesDialog::builder()
        .title(game.name.as_str())
        .content_width(720)
        .build();
    let page = adw::PreferencesPage::builder().build();

    // Filled in once all fields exist; path pickers call it after choosing.
    let save_holder: Rc<RefCell<Option<EditorSave>>> = Rc::new(RefCell::new(None));
    // Set after the executable controls exist; the Info card refreshes through
    // it so choosing an executable immediately clears the attention banner.
    let info_refresh_holder: InfoRefreshHolder = Rc::new(RefCell::new(None));

    let launch = game.effective_launch_mode();
    let uses_proton = game.is_windows() && launch == LaunchMode::Umu;

    let general = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "game"))
        .build();
    let (name_row, name_entry) = plain_entry(
        i18n::tr(lang, "name"),
        &game.name,
        i18n::tr(lang, "placeholder_name"),
    );
    general.add(&name_row);

    let exe_value = Rc::new(RefCell::new(game.executable.clone()));
    let exe_row = action_row(
        i18n::tr(lang, "executable"),
        game.executable
            .as_ref()
            .map(|path| path.display().to_string())
            .as_deref()
            .unwrap_or(i18n::tr(lang, "not_set")),
    );
    let exe_pick = path_button(i18n::tr(lang, "choose"));
    exe_row.add_suffix(&exe_pick);
    let exe_row_weak = exe_row.downgrade();
    let exe_value_weak = exe_value.clone();
    let ui_weak = ui.clone();
    let holder = save_holder.clone();
    let info_refresh_for_pick = info_refresh_holder.clone();
    exe_pick.connect_clicked(move |_| {
        let Some(row) = exe_row_weak.upgrade() else {
            return;
        };
        let value = exe_value_weak.clone();
        let ui = ui_weak.clone();
        let holder = holder.clone();
        let refresh = info_refresh_for_pick.clone();
        file_chooser(
            ui,
            "Select the game executable (usually .exe)",
            false,
            move |path| {
                row.set_subtitle(&path.display().to_string());
                *value.borrow_mut() = Some(path);
                if let Some(save) = holder.borrow().as_ref() {
                    save();
                }
                if let Some(refresh) = refresh.borrow().as_ref() {
                    refresh();
                }
            },
        );
    });
    if game.source == launcherx_core::model::Source::Local {
        general.add(&exe_row);
    }

    let (args_row, args_entry) = plain_entry(
        i18n::tr(lang, "arguments"),
        &game.arguments,
        i18n::tr(lang, "placeholder_arguments"),
    );
    general.add(&args_row);

    // Re-detect candidate executables inside the game folder.
    let exe_detect = path_button(i18n::tr(lang, "detect_executables"));
    exe_row.add_suffix(&exe_detect);
    let root_for_detect = game.meta_path(meta::ROOT).or_else(|| game.location());
    let apply_detected: Rc<dyn Fn(ExecutableCandidate)> = Rc::new({
        let ui = ui.clone();
        let game_id = game_id.to_string();
        let exe_row = exe_row.downgrade();
        let exe_value = exe_value.clone();
        let holder = save_holder.clone();
        let refresh = info_refresh_holder.clone();
        let root = root_for_detect.clone();
        move |candidate: ExecutableCandidate| {
            if let Some(row) = exe_row.upgrade() {
                row.set_subtitle(&candidate.path.display().to_string());
            }
            *exe_value.borrow_mut() = Some(candidate.path.clone());
            if let Some(root) = root.as_ref() {
                let mut state = ui.state.borrow_mut();
                if let Some(game) = state.library.game_mut(&game_id) {
                    local_import::apply_executable(game, root, &candidate);
                    let _ = state.library.save();
                }
            }
            if let Some(save) = holder.borrow().as_ref() {
                save();
            }
            if let Some(refresh) = refresh.borrow().as_ref() {
                refresh();
            }
            ui.update_tile(&game_id);
        }
    });
    {
        let apply_detected = apply_detected.clone();
        let ui = ui.clone();
        let game_name = game.name.clone();
        let root = root_for_detect.clone();
        exe_detect.connect_clicked(move |_| {
            let Some(root) = root.as_ref() else {
                ui.status_service.notify(
                    crate::status::StatusLevel::Error,
                    i18n::tr(lang, "status_game_folder_missing"),
                );
                return;
            };
            let selection = executables::select_executable(root);
            match selection {
                ExecutableSelection::Unique(candidate) => apply_detected(candidate),
                ExecutableSelection::Ambiguous(candidates) => {
                    let apply = apply_detected.clone();
                    open_executable_dialog(
                        ui.clone(),
                        &game_name,
                        Some(root),
                        candidates,
                        lang,
                        move |candidate| apply(candidate),
                        || {},
                    );
                }
                ExecutableSelection::None => {
                    ui.status_service.notify(
                        crate::status::StatusLevel::Error,
                        i18n::tr(lang, "status_no_executable"),
                    );
                }
            }
        });
    }

    let info_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "info"))
        .build();
    info_group.add_css_class("app-info-group");
    let info_body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .build();
    info_group.add(&info_body);
    let refresh_info: InfoRefresh = Rc::new({
        let ui = ui.clone();
        let game_id = game_id.to_string();
        let body = info_body.clone();
        let picker = exe_pick.downgrade();
        let exe_row = exe_row.downgrade();
        move || {
            let game = ui.state.borrow().library.game(&game_id).cloned();
            let Some(game) = game else {
                return;
            };
            let Some(picker) = picker.upgrade() else {
                return;
            };
            let input = info::GameInfoInput::from_game(&game);
            let view = info::info_view(&input);
            fill_info_body(&body, lang, &view, &picker);
            if let Some(row) = exe_row.upgrade() {
                // The attention banner is the single missing-executable UI;
                // hide the duplicate editable row until it is resolved.
                row.set_visible(view.attention.is_none());
            }
        }
    });
    *info_refresh_holder.borrow_mut() = Some(refresh_info.clone());
    refresh_info();

    page.add(&info_group);
    page.add(&general);

    let proton_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "proton_and_wine"))
        .build();
    let installed: Vec<PathBuf> = proton.iter().map(|item| item.path.clone()).collect();
    let mut options = vec![i18n::tr(lang, "global")];
    let labels: Vec<String> = proton.iter().map(ProtonInstallation::label).collect();
    options.extend(labels.iter().map(String::as_str));
    let selected = game
        .proton
        .as_ref()
        .and_then(|path| installed.iter().position(|item| item == path))
        .map(|index| index as u32 + 1)
        .unwrap_or(0);
    let proton_combo = combo_row(i18n::tr(lang, "proton_version"), &options, selected);
    proton_group.add(&proton_combo);

    let prefix_value = Rc::new(RefCell::new(game.prefix.clone()));
    let prefix_row = action_row(
        i18n::tr(lang, "wineprefix"),
        game.prefix
            .as_ref()
            .map(|path| path.display().to_string())
            .as_deref()
            .unwrap_or(i18n::tr(lang, "automatic_per_game")),
    );
    let prefix_pick = path_button(i18n::tr(lang, "choose"));
    prefix_row.add_suffix(&prefix_pick);
    // A picked prefix was a one-way choice: this restores the automatic
    // per-game prefix without closing the editor.
    let prefix_reset = path_button(i18n::tr(lang, "reset"));
    prefix_reset.set_sensitive(game.prefix.is_some());
    prefix_row.add_suffix(&prefix_reset);
    let prefix_row_weak = prefix_row.downgrade();
    let prefix_value_weak = prefix_value.clone();
    let prefix_reset_for_pick = prefix_reset.clone();
    let ui_for_prefix = ui.clone();
    let holder = save_holder.clone();
    prefix_pick.connect_clicked(move |_| {
        let Some(row) = prefix_row_weak.upgrade() else {
            return;
        };
        let value = prefix_value_weak.clone();
        let reset = prefix_reset_for_pick.clone();
        let ui = ui_for_prefix.clone();
        let holder = holder.clone();
        file_chooser(ui, "Select the WINEPREFIX directory", true, move |path| {
            row.set_subtitle(&path.display().to_string());
            *value.borrow_mut() = Some(path);
            reset.set_sensitive(true);
            if let Some(save) = holder.borrow().as_ref() {
                save();
            }
        });
    });
    {
        let prefix_row_weak = prefix_row.downgrade();
        let prefix_value = prefix_value.clone();
        let prefix_reset_weak = prefix_reset.downgrade();
        let holder = save_holder.clone();
        let ui_reset = ui.clone();
        let game_name = game.name.clone();
        let dialog_weak = dialog.downgrade();
        prefix_reset.connect_clicked(move |_| {
            let lang = i18n::resolve(ui_reset.state.borrow().settings.language.as_deref());
            let alert = adw::AlertDialog::builder()
                .heading(i18n::tr(lang, "reset_prefix_automatic"))
                .body(i18n::tr(lang, "reset_prefix_automatic_body"))
                .default_response("cancel")
                .close_response("cancel")
                .build();
            alert.add_responses(&[
                ("cancel", i18n::tr(lang, "cancel")),
                ("reset", i18n::tr(lang, "reset")),
            ]);
            let prefix_row_weak = prefix_row_weak.clone();
            let prefix_value = prefix_value.clone();
            let prefix_reset_weak = prefix_reset_weak.clone();
            let holder = holder.clone();
            let ui_reset = ui_reset.clone();
            let game_name = game_name.clone();
            alert.connect_response(None, move |_, response| {
                if response != "reset" {
                    return;
                }
                *prefix_value.borrow_mut() = None;
                if let Some(row) = prefix_row_weak.upgrade() {
                    row.set_subtitle(i18n::tr(lang, "automatic_per_game"));
                }
                if let Some(button) = prefix_reset_weak.upgrade() {
                    button.set_sensitive(false);
                }
                if let Some(save) = holder.borrow().as_ref() {
                    save();
                }
                ui_reset.status_service.notify(
                    crate::status::StatusLevel::Info,
                    i18n::fill(lang, "status_prefix_automatic", &[("name", &game_name)]),
                );
            });
            if let Some(dialog) = dialog_weak.upgrade() {
                cursors::apply_on_map(&alert);
                alert.present(Some(&dialog));
            }
        });
    }
    proton_group.add(&prefix_row);

    if uses_proton {
        page.add(&proton_group);
    }

    let redist_value = Rc::new(RefCell::new(game.winetricks_verbs.clone()));
    if uses_proton {
        let components_group = adw::PreferencesGroup::builder()
            .title(i18n::tr(lang, "windows_components"))
            .build();

        let preset_labels = [
            i18n::tr(lang, "winetricks_preset_global"),
            i18n::tr(lang, "winetricks_preset_minimal"),
            i18n::tr(lang, "winetricks_preset_common"),
            i18n::tr(lang, "winetricks_preset_moderate"),
            i18n::tr(lang, "winetricks_preset_aggressive"),
            i18n::tr(lang, "winetricks_preset_custom"),
        ];
        let preset_list = gtk::StringList::new(&preset_labels);
        let preset_row = adw::ComboRow::builder()
            .title(i18n::tr(lang, "winetricks_preset"))
            .model(&preset_list)
            .selected(winetricks_preset_index(game.winetricks_verbs.as_deref()))
            .build();
        let (game_verbs_row, game_verbs_entry) = plain_entry(
            i18n::tr(lang, "winetricks_game_verbs"),
            game.winetricks_verbs.as_deref().unwrap_or(""),
            i18n::tr(lang, "placeholder_verbs"),
        );
        let preset_handler: Rc<RefCell<Option<glib::SignalHandlerId>>> =
            Rc::new(RefCell::new(None));
        let entry_handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
        {
            let redist_value = redist_value.clone();
            let game_verbs_entry = game_verbs_entry.clone();
            let entry_handler = entry_handler.clone();
            let holder = save_holder.clone();
            let id = preset_row.connect_selected_notify(move |row| {
                let entry_id = entry_handler.borrow();
                if let Some(id) = entry_id.as_ref() {
                    game_verbs_entry.block_signal(id);
                }
                match row.selected() {
                    0 => {
                        *redist_value.borrow_mut() = None;
                        game_verbs_entry.set_text("");
                    }
                    selected => {
                        if let Some(preset) = selected
                            .checked_sub(1)
                            .and_then(|index| winetricks::Preset::ALL.get(index as usize))
                        {
                            *redist_value.borrow_mut() = Some(preset.verbs().to_string());
                            game_verbs_entry.set_text(preset.verbs());
                        }
                    }
                }
                if let Some(id) = entry_id.as_ref() {
                    game_verbs_entry.unblock_signal(id);
                }
                if let Some(save) = holder.borrow().as_ref() {
                    save();
                }
            });
            *preset_handler.borrow_mut() = Some(id);
        }
        {
            let redist_value = redist_value.clone();
            let preset_row = preset_row.clone();
            let preset_handler = preset_handler.clone();
            let holder = save_holder.clone();
            let id = game_verbs_entry.connect_changed(move |entry| {
                let text = entry.text().trim().to_string();
                *redist_value.borrow_mut() = if text.is_empty() {
                    None
                } else {
                    Some(text.clone())
                };
                let combo_id = preset_handler.borrow();
                if let Some(id) = combo_id.as_ref() {
                    preset_row.block_signal(id);
                }
                preset_row.set_selected(winetricks_preset_index(if text.is_empty() {
                    None
                } else {
                    Some(&text)
                }));
                if let Some(id) = combo_id.as_ref() {
                    preset_row.unblock_signal(id);
                }
                if let Some(save) = holder.borrow().as_ref() {
                    save();
                }
            });
            *entry_handler.borrow_mut() = Some(id);
        }
        components_group.add(&preset_row);
        components_group.add(&game_verbs_row);

        let components_row = action_row(
            i18n::tr(lang, "install_windows_components"),
            i18n::tr(lang, "windows_components_hint"),
        );
        let install_button = gtk::Button::builder()
            .label(i18n::tr(lang, "install_now"))
            .valign(gtk::Align::Center)
            .build();
        {
            let ui = ui.clone();
            let components_game_id = game_id.to_string();
            let holder = save_holder.clone();
            install_button.connect_clicked(move |button| {
                if let Some(save) = holder.borrow().as_ref() {
                    save();
                }
                let (game, settings, dirs, running) = {
                    let state = ui.state.borrow();
                    let Some(game) = state.library.game(&components_game_id).cloned() else {
                        return;
                    };
                    (
                        game,
                        state.settings.clone(),
                        state.dirs.clone(),
                        ui.game_status(&components_game_id) != GameStatus::Idle,
                    )
                };
                if running {
                    ui.status_service.notify(
                        crate::status::StatusLevel::Info,
                        crate::status::game_running(lang, &game.name),
                    );
                    return;
                }
                let plan = match winetricks::sync_plan(&game, &settings, &dirs, true) {
                    Ok(plan) => plan,
                    Err(error) => {
                        ui.status_service.notify(
                            crate::status::StatusLevel::Error,
                            crate::status::components_error(lang, &game.name, &error),
                        );
                        return;
                    }
                };
                if plan.stale.is_empty() && plan.pending.is_empty() {
                    ui.status_service.notify(
                        crate::status::StatusLevel::Info,
                        crate::status::components_nothing(lang),
                    );
                    return;
                }
                if !plan.desired.is_empty() && winetricks::find().is_none() {
                    ui.status_service.notify(
                        crate::status::StatusLevel::Error,
                        i18n::tr(lang, "status_winetricks_missing"),
                    );
                    return;
                }
                button.set_sensitive(false);
                let name = game.name.clone();
                let message = if plan.stale.is_empty() {
                    crate::status::components_installing_list(lang, &name, &plan.pending.join(" "))
                } else {
                    crate::status::components_rebuilding(lang, &name, &plan.stale.join(" "))
                };
                let task =
                    ui.status_service
                        .begin(crate::status::StatusKind::Components, message, None);
                std::thread::spawn(move || {
                    let report = winetricks::sync(&game, &settings, &dirs, true);
                    match report.error {
                        Some(error) => {
                            task.fail(crate::status::components_error(lang, &name, &error))
                        }
                        None if report.reset => {
                            task.finish(crate::status::components_reset_ready(lang, &name))
                        }
                        None => task.finish(crate::status::components_ready(lang, &name)),
                    }
                });
            });
        }
        components_row.add_suffix(&install_button);
        components_group.add(&components_row);
        page.add(&components_group);
    }

    let cover_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "cover"))
        .build();
    let cover_detail = {
        let base = game
            .cover
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| i18n::tr(lang, "none").to_string());
        let sources = launcherx_core::cover_sources::CoverSources::open(
            launcherx_core::cover_sources::sources_file(&dirs),
        );
        match sources.get(&game.id) {
            Some(source) if source.manual => format!("{base} · manual"),
            Some(source)
                if game.cover.is_none()
                    && source.outcome == launcherx_core::cover_sources::CoverOutcome::NotFound =>
            {
                format!("{base} · not found")
            }
            Some(source)
                if game.cover.is_none()
                    && source.outcome == launcherx_core::cover_sources::CoverOutcome::Error =>
            {
                format!("{base} · last lookup failed")
            }
            Some(source) => format!("{base} · {}", source.provider.label()),
            None => base,
        }
    };
    let cover_row = action_row(i18n::tr(lang, "cover_art"), &cover_detail);
    let cover_button = path_button(i18n::tr(lang, "browse_covers"));
    cover_row.add_suffix(&cover_button);
    let ui_weak = ui.clone();
    let game_id_owned = game.id.clone();
    let cover_row_weak = cover_row.downgrade();
    let parent = dialog.clone();
    cover_button.connect_clicked(move |_| {
        let kind = match ui_weak.state.borrow().settings.cover_type {
            CoverType::Static => GridType::Static,
            CoverType::Animated => GridType::Animated,
        };
        open_cover_picker(
            ui_weak.clone(),
            &game_id_owned,
            kind,
            &parent,
            Some(cover_row_weak.clone()),
        );
    });
    cover_group.add(&cover_row);
    ui.editor_cover_rows
        .borrow_mut()
        .insert(game.id.clone(), cover_row.downgrade());
    let automatic_row = action_row(
        i18n::tr(lang, "automatic_cover"),
        i18n::tr(lang, "automatic_cover_desc"),
    );
    let automatic_button = path_button(i18n::tr(lang, "restore"));
    automatic_row.add_suffix(&automatic_button);
    {
        let ui = ui.clone();
        let id = game.id.clone();
        automatic_button.connect_clicked(move |_| {
            let sources_file = launcherx_core::cover_sources::sources_file(&ui.state.borrow().dirs);
            let mut sources = launcherx_core::cover_sources::CoverSources::open(&sources_file);
            sources.remove(&id);
            let _ = sources.save();
            let game = ui.state.borrow().library.game(&id).cloned();
            if let Some(game) = game {
                ui.start_cover_download(vec![game], true, false, false);
            }
        });
    }
    cover_group.add(&automatic_row);
    page.add(&cover_group);

    let actions = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "actions"))
        .build();

    if let Some(location) = game.location() {
        let open_row = action_row(
            i18n::tr(lang, "open_game_folder"),
            &location.display().to_string(),
        );
        let open_button = path_button(i18n::tr(lang, "open"));
        open_row.add_suffix(&open_button);
        open_button.connect_clicked(move |_| {
            let _ = gio::AppInfo::launch_default_for_uri(
                &gio::File::for_path(&location).uri(),
                gio::AppLaunchContext::NONE,
            );
        });
        actions.add(&open_row);
    }

    let danger_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "danger_zone"))
        .build();
    if game.source == launcherx_core::model::Source::Local {
        let folder = game
            .meta_path(meta::ROOT)
            .or_else(|| game.location())
            .map(|path| path.display().to_string())
            .unwrap_or_default();

        let remove_row = action_row(
            i18n::tr(lang, "remove_game"),
            i18n::tr(lang, "remove_game_sub"),
        );
        let remove_button = gtk::Button::builder()
            .label(i18n::tr(lang, "remove"))
            .css_classes(["destructive-action"])
            .valign(gtk::Align::Center)
            .build();
        remove_row.add_suffix(&remove_button);
        let ui_weak = ui.clone();
        let id = game.id.clone();
        let name = game.name.clone();
        let folder_for_body = folder.clone();
        let dialog_weak = dialog.downgrade();
        let dialog_for_present = dialog_weak.clone();
        remove_button.connect_clicked(move |_| {
            let lang = i18n::resolve(ui_weak.state.borrow().settings.language.as_deref());
            let body = i18n::fill(
                lang,
                "remove_game_confirm",
                &[("name", &name), ("path", &folder_for_body)],
            );
            let switch = gtk::Switch::builder()
                .active(false)
                .valign(gtk::Align::Center)
                .build();
            let toggle_label = gtk::Label::builder()
                .label(i18n::tr(lang, "remove_prefix_toggle"))
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .build();
            let toggle = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(12)
                .margin_top(8)
                .build();
            toggle.append(&toggle_label);
            toggle.append(&switch);
            let alert = adw::AlertDialog::builder()
                .heading(i18n::tr(lang, "remove_game"))
                .body(body)
                .default_response("cancel")
                .close_response("cancel")
                .build();
            alert.set_extra_child(Some(&toggle));
            alert.add_responses(&[
                ("cancel", i18n::tr(lang, "cancel")),
                ("remove", i18n::tr(lang, "remove")),
            ]);
            alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
            let ui = ui_weak.clone();
            let id = id.clone();
            let dialog_weak = dialog_weak.clone();
            alert.connect_response(None, move |_, response| {
                if response != "remove" {
                    return;
                }
                let delete_prefix = switch.is_active();
                if let Some(dialog) = dialog_weak.upgrade() {
                    let _ = dialog.close();
                }
                ui.remove_local_game(&id, delete_prefix);
            });
            if let Some(dialog) = dialog_for_present.upgrade() {
                cursors::apply_on_map(&alert);
                alert.present(Some(&dialog));
            }
        });
        danger_group.add(&remove_row);

        page.add(&actions);
        page.add(&danger_group);
    } else {
        page.add(&actions);
    }
    dialog.add(&page);
    fill_preferences_page(page.upcast_ref());
    let ui_close = ui.clone();
    let editor_id = game_id.to_string();
    let holder = save_holder.clone();
    dialog.connect_closed(move |_| {
        // A field can still hold an edit when the dialog is dismissed with Esc
        // or the close button: focus-out is not guaranteed in that case.
        if let Some(save) = holder.borrow().as_ref() {
            save();
        }
        ui_close.editor_cover_rows.borrow_mut().remove(&editor_id);
        persist(&ui_close);
        ui_close.resume_animations();
    });

    // Autosave: persist as soon as a field is applied or a switch toggled.
    let last_name = Rc::new(RefCell::new(game.name.clone()));
    let save: EditorSave = Rc::new({
        let ui = ui.clone();
        let game_id = game_id.to_string();
        let name_entry = name_entry.clone();
        let args_entry = args_entry.clone();
        let proton_combo = proton_combo.clone();
        let installed = installed.clone();
        let exe_value = exe_value.clone();
        let prefix_value = prefix_value.clone();
        let redist_value = redist_value.clone();
        let last_name = last_name.clone();
        move || {
            let name = name_entry.text().trim().to_string();
            let name_changed = !name.is_empty() && name != *last_name.borrow();
            let proton_selected = proton_combo.selected() as usize;
            let proton_path = proton_selected
                .checked_sub(1)
                .and_then(|index| installed.get(index))
                .cloned();
            let mut structure_changed = false;
            let mut state = ui.state.borrow_mut();
            if let Some(game) = state.library.game_mut(&game_id) {
                if !name.is_empty() {
                    game.name = name.clone();
                }
                if name_changed {
                    game.meta
                        .insert(meta::CUSTOM_NAME.into(), serde_json::Value::Bool(true));
                    game.meta.insert(
                        meta::NAME_SOURCE.into(),
                        serde_json::Value::String("user".into()),
                    );
                }
                game.arguments = args_entry.text().to_string();
                game.executable = exe_value.borrow().clone();
                if let Some(exe) = &game.executable {
                    let windows = exe
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
                    if game.source == launcherx_core::model::Source::Local {
                        game.meta.insert(
                            meta::PLATFORM.into(),
                            serde_json::Value::String(
                                if windows { "windows" } else { "linux" }.to_string(),
                            ),
                        );
                    }
                }
                game.launch_mode = game.effective_launch_mode();
                let use_proton = game.is_windows() && game.launch_mode == LaunchMode::Umu;
                if use_proton {
                    game.proton = proton_path;
                    game.prefix = prefix_value.borrow().clone();
                    game.winetricks_verbs = redist_value.borrow().clone();
                } else {
                    game.proton = None;
                    game.prefix = None;
                    game.winetricks_verbs = None;
                    if game.launch_mode == LaunchMode::Native {
                        game.online_fix = false;
                    }
                }
                structure_changed = name_changed;
            }
            drop(state);
            if structure_changed {
                // Big Picture may be the visible layer; its Home and browser
                // order and search text depend on these fields.
                ui.content_generation.set(ui.content_generation.get() + 1);
            }
            ui.schedule_save_library();
            *last_name.borrow_mut() = name;
            ui.update_tile(&game_id);

            let due = cover_refresh_due(name_changed, false, false);
            if due {
                let game = ui.state.borrow().library.game(&game_id).cloned();
                let Some(game) = game else {
                    return;
                };
                let sources = launcherx_core::cover_sources::CoverSources::open(
                    launcherx_core::cover_sources::sources_file(&ui.state.borrow().dirs),
                );
                if sources.is_manual(&game_id) {
                    ui.status_service.notify(
                        crate::status::StatusLevel::Info,
                        i18n::tr(ui.lang(), "manual_cover_kept"),
                    );
                } else {
                    ui.start_cover_download(vec![game], true, false, false);
                }
            }
        }
    });
    *save_holder.borrow_mut() = Some(save.clone());

    for entry in [&name_entry, &args_entry] {
        let save_apply = save.clone();
        entry.connect_activate(move |_| save_apply());
        let focus = gtk::EventControllerFocus::new();
        let save_focus = save.clone();
        focus.connect_leave(move |_| save_focus());
        entry.add_controller(focus);
    }
    {
        let save = save.clone();
        proton_combo.connect_selected_notify(move |_| save());
    }

    cursors::apply_on_map(&dialog);
    dialog.present(Some(&ui.window));
    if std::env::var_os("LX_INFO_BOUNDS").is_some() {
        let body = info_body.clone();
        let info_group = info_group.clone();
        let general = general.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
            let Some(icon) = find_first_class(body.upcast_ref(), "app-info-icon") else {
                eprintln!("INFO_BOUNDS missing icon");
                return;
            };
            let info_title = find_text_label(info_group.upcast_ref(), i18n::tr(lang, "info"));
            let general_title = find_text_label(general.upcast_ref(), i18n::tr(lang, "game"));
            let name_label = find_text_label(general.upcast_ref(), i18n::tr(lang, "name"));
            let title_bounds = info_title
                .as_ref()
                .and_then(|title| dialog.compute_bounds(title));
            let general_title_bounds = general_title
                .as_ref()
                .and_then(|title| dialog.compute_bounds(title));
            let name_bounds = name_label
                .as_ref()
                .and_then(|label| dialog.compute_bounds(label));
            let icon_bounds = dialog.compute_bounds(&icon);
            let tile_bounds = find_first_class(body.upcast_ref(), "app-info-tile")
                .and_then(|tile| dialog.compute_bounds(&tile));
            let body_bounds = dialog.compute_bounds(&body);
            let flow_bounds = body
                .first_child()
                .and_then(|flow| dialog.compute_bounds(&flow));
            let info_group_bounds = dialog.compute_bounds(&info_group);
            let general_group_bounds = dialog.compute_bounds(&general);
            let info_list = find_first_class(info_group.upcast_ref(), "boxed-list")
                .and_then(|list| dialog.compute_bounds(&list));
            let general_list = find_first_class(general.upcast_ref(), "boxed-list")
                .and_then(|list| dialog.compute_bounds(&list));
            let image = icon.first_child();
            let image_center = image.as_ref().and_then(|image| {
                image.compute_point(
                    &icon,
                    &gtk::graphene::Point::new(
                        image.width() as f32 / 2.0,
                        image.height() as f32 / 2.0,
                    ),
                )
            });
            eprintln!(
                "INFO_BOUNDS info_title_x={:?} general_title_x={:?} name_x={:?} body_x={:?} flow_x={:?} tile_x={:?} icon_x={:?} icon_size={}x{} image_center={:?} square_center=({:.1},{:.1})",
                title_bounds.map(|rect| rect.x()),
                general_title_bounds.map(|rect| rect.x()),
                name_bounds.map(|rect| rect.x()),
                body_bounds.map(|rect| rect.x()),
                flow_bounds.map(|rect| rect.x()),
                tile_bounds.map(|rect| rect.x()),
                icon_bounds.map(|rect| rect.x()),
                icon.width(),
                icon.height(),
                image_center.map(|point| (point.x(), point.y())),
                icon.width() as f64 / 2.0,
                icon.height() as f64 / 2.0,
            );
            eprintln!(
                "INFO_GROUP_BOUNDS info={:?} general={:?} info_list={:?} general_list={:?}",
                info_group_bounds.map(|rect| (rect.x(), rect.width())),
                general_group_bounds.map(|rect| (rect.x(), rect.width())),
                info_list.map(|rect| (rect.x(), rect.width())),
                general_list.map(|rect| (rect.x(), rect.width())),
            );
        });
    }
    tracing::debug!("editor built in {:?}", started.elapsed());
}

// ---------------------------------------------------------------------------
// Cover picker
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum PickerPick {
    Sgdb {
        grid: Grid,
        kind: GridType,
        api_key: String,
    },
    Candidate(CoverCandidate),
}

#[derive(Clone)]
struct PickerItem {
    key: String,
    title: String,
    provider: String,
    detail: String,
    animate_url: Option<String>,
    pick: PickerPick,
}

enum PickerMessage {
    Item {
        generation: u64,
        item: Box<PickerItem>,
    },
    Preview {
        generation: u64,
        key: String,
        path: PathBuf,
    },
    Animated {
        generation: u64,
        key: String,
        path: PathBuf,
    },
    Error {
        generation: u64,
        provider: String,
        message: String,
    },
    Done {
        generation: u64,
    },
}

pub fn open_cover_picker(
    ui: Rc<Ui>,
    game_id: &str,
    initial_kind: GridType,
    parent: &impl IsA<gtk::Widget>,
    cover_row: Option<glib::WeakRef<adw::ActionRow>>,
) {
    let started = std::time::Instant::now();
    let (game, dirs, lang) = {
        let state = ui.state.borrow();
        let Some(game) = state.library.game(game_id).cloned() else {
            return;
        };
        (
            game,
            state.dirs.clone(),
            i18n::resolve(state.settings.language.as_deref()),
        )
    };
    let providers_enabled = ui
        .state
        .borrow()
        .settings
        .providers
        .iter()
        .any(|config| config.enabled && config.has_credentials());
    if !providers_enabled {
        ui.status_service.notify(
            crate::status::StatusLevel::Error,
            i18n::tr(lang, "cover_no_providers"),
        );
        return;
    }
    ui.pause_animations();

    let dialog = adw::Dialog::builder()
        .title(i18n::tr(lang, "choose_a_cover"))
        .content_width(820)
        .content_height(660)
        .build();
    let header = adw::HeaderBar::new();
    let search = gtk::SearchEntry::builder()
        .placeholder_text(i18n::tr(lang, "picker_search_placeholder"))
        .text(game.search_title())
        .width_request(320)
        .build();
    header.set_title_widget(Some(&search));
    let kind_group = adw::ToggleGroup::builder().build();
    let static_toggle = adw::Toggle::builder()
        .label(i18n::tr(lang, "static"))
        .build();
    static_toggle.set_name(Some("static"));
    let animated_toggle = adw::Toggle::builder()
        .label(i18n::tr(lang, "animated"))
        .build();
    animated_toggle.set_name(Some("animated"));
    kind_group.add(static_toggle);
    kind_group.add(animated_toggle);
    kind_group.set_active_name(Some(match initial_kind {
        GridType::Static => "static",
        GridType::Animated => "animated",
    }));
    header.pack_start(&kind_group);

    let status = gtk::Label::builder()
        .xalign(0.0)
        .margin_top(8)
        .margin_start(16)
        .margin_end(16)
        .css_classes(["caption", "dim-label"])
        .build();
    let flow = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(4)
        .column_spacing(12)
        .row_spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(16)
        .margin_end(16)
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&flow)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    content.append(&status);
    content.append(&scrolled);
    let toolbar = adw::ToolbarView::builder().build();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));

    let (tx, rx) = std::sync::mpsc::channel::<PickerMessage>();
    let rx = Rc::new(RefCell::new(rx));
    let images: Rc<RefCell<HashMap<String, gtk::Picture>>> = Rc::new(RefCell::new(HashMap::new()));
    let generation = Rc::new(Cell::new(0u64));
    let result_count = Rc::new(Cell::new(0usize));
    let dialog_weak = dialog.downgrade();
    let game_id_owned = game_id.to_string();
    let cover_row_click = cover_row.clone();
    let dirs_for_cards = dirs.clone();

    let trigger: Rc<dyn Fn()> = Rc::new({
        let ui = ui.clone();
        let game = game.clone();
        let search = search.clone();
        let kind_group = kind_group.clone();
        let tx = tx.clone();
        let generation = generation.clone();
        let flow = flow.clone();
        let images = images.clone();
        let status = status.clone();
        let result_count = result_count.clone();
        move || {
            let query = search.text().trim().to_string();
            if query.is_empty() {
                flow.remove_all();
                images.borrow_mut().clear();
                clear_picker_previews(&ui);
                status.set_label(i18n::tr(ui.lang(), "picker_no_results"));
                return;
            }
            let kind = if kind_group.active_name().as_deref() == Some("animated") {
                GridType::Animated
            } else {
                GridType::Static
            };
            let next = generation.get() + 1;
            generation.set(next);
            result_count.set(0);
            flow.remove_all();
            images.borrow_mut().clear();
            clear_picker_previews(&ui);
            status.set_label(i18n::tr(ui.lang(), "picker_searching"));
            let configs = ui.state.borrow().settings.providers.clone();
            spawn_picker_search(
                game.clone(),
                query,
                kind,
                configs,
                tx.clone(),
                next,
                dirs_for_cards.clone(),
            );
        }
    });

    let debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    search.connect_search_changed({
        let trigger = trigger.clone();
        let debounce = debounce.clone();
        move |_| {
            if let Some(id) = debounce.borrow_mut().take() {
                id.remove();
            }
            let trigger = trigger.clone();
            let debounce_inner = debounce.clone();
            let id =
                glib::timeout_add_local_once(std::time::Duration::from_millis(320), move || {
                    *debounce_inner.borrow_mut() = None;
                    trigger();
                });
            *debounce.borrow_mut() = Some(id);
        }
    });
    kind_group.connect_active_name_notify({
        let trigger = trigger.clone();
        move |_| trigger()
    });
    trigger();

    let flow_weak = flow.downgrade();
    let images_weak = images.clone();
    let generation_weak = generation.clone();
    let result_count_weak = result_count.clone();
    let status_weak = status.downgrade();
    let ui_for_cards = ui.clone();
    let dialog_for_cards = dialog_weak.clone();
    let id_for_cards = game_id_owned.clone();
    let dirs_for_click = dirs.clone();
    let cover_row_for_cards = cover_row_click.clone();
    let rx_weak = rx.clone();
    let poll = glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        let Some(_dialog) = dialog_for_cards.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let mut messages = Vec::new();
        if let Ok(rx) = rx_weak.try_borrow() {
            while let Ok(message) = rx.try_recv() {
                messages.push(message);
            }
        }
        for message in messages {
            match message {
                PickerMessage::Item { generation, item } if generation == generation_weak.get() => {
                    let item = *item;
                    if images_weak.borrow().contains_key(&item.key) {
                        continue;
                    }
                    let Some(flow) = flow_weak.upgrade() else {
                        continue;
                    };
                    build_picker_card(
                        &ui_for_cards,
                        &id_for_cards,
                        &dirs_for_click,
                        &dialog_for_cards,
                        &cover_row_for_cards,
                        &images_weak,
                        &flow,
                        item,
                        lang,
                    );
                    let count = result_count_weak.get() + 1;
                    result_count_weak.set(count);
                    if let Some(status) = status_weak.upgrade() {
                        status.set_label(&match lang {
                            Lang::It => format!("{count} copertine trovate"),
                            Lang::En => format!("{count} covers found"),
                        });
                    }
                }
                PickerMessage::Preview {
                    generation,
                    key,
                    path,
                } if generation == generation_weak.get() => {
                    if let Some(picture) = images_weak.borrow().get(&key) {
                        picture.set_file(Some(&gio::File::for_path(&path)));
                    }
                }
                PickerMessage::Animated {
                    generation,
                    key,
                    path,
                } if generation == generation_weak.get() => {
                    let id = format!("picker:{key}");
                    if let Some(preview) = ui_for_cards.picker_previews.borrow().get(&id) {
                        let my_generation = animated::invalidate(&preview.generation);
                        animated::spawn_with_fps_limit(
                            id,
                            path,
                            preview.generation.clone(),
                            my_generation,
                            ui_for_cards.tx.clone(),
                            160,
                            240,
                            0,
                            animated::next_token(),
                            // Previews use their own cache directory: the
                            // decoding prune keeps only the current size and
                            // would otherwise wipe the grid's tile-sized cache.
                            ui_for_cards.anim_cache_dir.join("picker"),
                        );
                    }
                }
                PickerMessage::Error {
                    generation,
                    provider,
                    message,
                } if generation == generation_weak.get() => {
                    tracing::warn!("cover picker {provider}: {message}");
                    if let Some(status) = status_weak.upgrade() {
                        status.set_label(&format!("{provider}: {message}"));
                    }
                }
                PickerMessage::Done { generation }
                    if generation == generation_weak.get() && result_count_weak.get() == 0 =>
                {
                    if let Some(status) = status_weak.upgrade() {
                        status.set_label(i18n::tr(lang, "picker_no_results"));
                    }
                }
                _ => {}
            }
        }
        glib::ControlFlow::Continue
    });
    let _ = poll;

    let ui_closed = ui.clone();
    dialog.connect_closed(move |_| {
        clear_picker_previews(&ui_closed);
        ui_closed.resume_animations();
    });
    cursors::apply_on_map(&dialog);
    dialog.present(Some(parent));
    tracing::debug!("cover picker built in {:?}", started.elapsed());
}

fn clear_picker_previews(ui: &Rc<Ui>) {
    let mut previews = ui.picker_previews.borrow_mut();
    for (_, preview) in previews.drain() {
        preview.generation.fetch_add(1, Ordering::SeqCst);
    }
}

fn spawn_picker_search(
    game: Game,
    query: String,
    kind: GridType,
    configs: Vec<ProviderConfig>,
    tx: std::sync::mpsc::Sender<PickerMessage>,
    generation: u64,
    dirs: AppDirs,
) {
    let tasks: Vec<ProviderConfig> = configs
        .into_iter()
        .filter(|config| config.enabled && config.has_credentials())
        // Static providers cannot return animated art. In the Animate tab they
        // would only add static covers, so keep the list strict.
        .filter(|config| kind != GridType::Animated || config.kind == ProviderKind::SteamGridDb)
        .collect();
    if tasks.is_empty() {
        let _ = tx.send(PickerMessage::Done { generation });
        return;
    }
    let pending = Arc::new(std::sync::atomic::AtomicUsize::new(tasks.len()));
    let mut search_game = game;
    search_game.name = query.clone();
    for config in tasks {
        let tx = tx.clone();
        let pending = pending.clone();
        let search_game = search_game.clone();
        let dirs = dirs.clone();
        let query = query.clone();
        std::thread::spawn(move || {
            match config.kind {
                ProviderKind::SteamGridDb => {
                    let client = SgdbClient::new(config.api_key.trim());
                    let found = client
                        .search(&query)
                        .map_err(|error| error.to_string())
                        .and_then(|matches| {
                            let best = matches
                                .iter()
                                .filter_map(|item| {
                                    let score = launcherx_core::cover_search::match_score(
                                        &query, &item.name,
                                    );
                                    (score >= launcherx_core::cover_search::MATCH_THRESHOLD)
                                        .then_some((score, item))
                                })
                                .max_by(|a, b| {
                                    a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
                                })
                                .map(|(_, item)| item)
                                .ok_or_else(|| "no matching game".to_string())?;
                            client
                                .grids(best.id, kind)
                                .map(|grids| (best.name.clone(), grids))
                                .map_err(|error| error.to_string())
                        });
                    match found {
                        Ok((title, grids)) => {
                            let mut previews = Vec::new();
                            let mut animations = Vec::new();
                            let animated_tab = kind == GridType::Animated;
                            for (index, grid) in grids.into_iter().take(30).enumerate() {
                                let url_lower = grid.url.to_ascii_lowercase();
                                let decodable_animation = url_lower.ends_with(".webp")
                                    || url_lower.ends_with(".gif")
                                    || url_lower.ends_with(".png");
                                let animate_url = if animated_tab
                                    && index < 6
                                    && !grid.url.is_empty()
                                    && decodable_animation
                                {
                                    Some(grid.url.clone())
                                } else {
                                    None
                                };
                                // Never show static artwork in the Animate tab.
                                if animated_tab && animate_url.is_none() {
                                    continue;
                                }
                                let preview_url = if !animated_tab
                                    && !grid.thumb.is_empty()
                                    && !grid.thumb.to_ascii_lowercase().ends_with(".webm")
                                {
                                    grid.thumb.clone()
                                } else {
                                    String::new()
                                };
                                let key = if grid.url.is_empty() {
                                    preview_url.clone()
                                } else {
                                    grid.url.clone()
                                };
                                let detail = format!(
                                    "{}×{}{}",
                                    grid.width,
                                    grid.height,
                                    if grid.mime.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · {}", grid.mime)
                                    }
                                );
                                let item = PickerItem {
                                    key: key.clone(),
                                    title: title.clone(),
                                    provider: ProviderKind::SteamGridDb.label().to_string(),
                                    detail,
                                    animate_url: animate_url.clone(),
                                    pick: PickerPick::Sgdb {
                                        grid,
                                        kind,
                                        api_key: config.api_key.clone(),
                                    },
                                };
                                let _ = tx.send(PickerMessage::Item {
                                    generation,
                                    item: Box::new(item),
                                });
                                if !preview_url.is_empty() {
                                    previews.push((key.clone(), preview_url));
                                }
                                if let Some(url) = animate_url {
                                    animations.push((key, url));
                                }
                            }
                            // Four static previews at a time keep the grid
                            // responsive without opening dozens of connections.
                            for chunk in previews.chunks(4) {
                                std::thread::scope(|scope| {
                                    for (key, url) in chunk {
                                        let tx = tx.clone();
                                        let key = key.clone();
                                        let url = url.clone();
                                        let dirs = dirs.clone();
                                        scope.spawn(move || {
                                            match covers::cache_thumbnail(&dirs, &url) {
                                                Ok(path) => {
                                                    let _ = tx.send(PickerMessage::Preview {
                                                        generation,
                                                        key,
                                                        path,
                                                    });
                                                }
                                                Err(error) => {
                                                    tracing::warn!(
                                                        "cover preview {url} failed: {error}"
                                                    );
                                                }
                                            }
                                        });
                                    }
                                });
                            }
                            // Animated previews are larger; load only the first
                            // few and replace the static poster when ready.
                            for (key, url) in animations {
                                match covers::cache_thumbnail(&dirs, &url) {
                                    Ok(path) => {
                                        let _ = tx.send(PickerMessage::Animated {
                                            generation,
                                            key,
                                            path,
                                        });
                                    }
                                    Err(error) => {
                                        tracing::warn!(
                                            "animated cover preview {url} failed: {error}"
                                        );
                                    }
                                }
                            }
                        }
                        Err(message) => {
                            let _ = tx.send(PickerMessage::Error {
                                generation,
                                provider: ProviderKind::SteamGridDb.label().to_string(),
                                message,
                            });
                        }
                    }
                }
                kind => match providers::fetch(kind, &search_game, &config) {
                    Ok(candidate) => {
                        let key = candidate.url.clone();
                        let detail = if candidate.width > 0 && candidate.height > 0 {
                            format!("{}×{}", candidate.width, candidate.height)
                        } else {
                            String::new()
                        };
                        let item = PickerItem {
                            key: key.clone(),
                            title: candidate.title.clone(),
                            provider: kind.label().to_string(),
                            detail,
                            animate_url: None,
                            pick: PickerPick::Candidate(candidate),
                        };
                        let _ = tx.send(PickerMessage::Item {
                            generation,
                            item: Box::new(item),
                        });
                        match covers::cache_thumbnail(&dirs, &key) {
                            Ok(path) => {
                                let _ = tx.send(PickerMessage::Preview {
                                    generation,
                                    key,
                                    path,
                                });
                            }
                            Err(error) => {
                                tracing::warn!("cover preview {key} failed: {error}");
                            }
                        }
                    }
                    Err(error) if error.is_missing() => {}
                    Err(error) => {
                        let _ = tx.send(PickerMessage::Error {
                            generation,
                            provider: kind.label().to_string(),
                            message: error.to_string(),
                        });
                    }
                },
            }
            if pending.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
                let _ = tx.send(PickerMessage::Done { generation });
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn build_picker_card(
    ui: &Rc<Ui>,
    game_id: &str,
    dirs: &AppDirs,
    dialog: &glib::WeakRef<adw::Dialog>,
    cover_row: &Option<glib::WeakRef<adw::ActionRow>>,
    images: &Rc<RefCell<HashMap<String, gtk::Picture>>>,
    flow: &gtk::FlowBox,
    item: PickerItem,
    lang: Lang,
) {
    let overlay = gtk::Overlay::builder()
        .width_request(170)
        .height_request(240)
        .build();
    let placeholder = gtk::Image::from_icon_name("image-x-generic-symbolic");
    placeholder.set_pixel_size(44);
    placeholder.add_css_class("dim-label");
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .width_request(160)
        .height_request(240)
        .valign(gtk::Align::Start)
        .css_classes(["picker-preview"])
        .build();
    overlay.set_child(Some(&placeholder));
    overlay.add_overlay(&picture);
    if item.animate_url.is_some() {
        ui.picker_previews.borrow_mut().insert(
            format!("picker:{}", item.key),
            crate::app::PickerPreview {
                picture: picture.clone(),
                generation: Arc::new(AtomicU64::new(0)),
            },
        );
    }
    images.borrow_mut().insert(item.key.clone(), picture);

    let button = gtk::Button::builder()
        .css_classes(["card", "picker-card"])
        .tooltip_text(&item.provider)
        .valign(gtk::Align::Start)
        .build();
    button.set_child(Some(&overlay));
    let title = gtk::Label::builder()
        .label(&item.title)
        .wrap(true)
        .lines(2)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    let meta = gtk::Label::builder()
        .label(if item.detail.is_empty() {
            item.provider.clone()
        } else {
            format!("{} · {}", item.provider, item.detail)
        })
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .width_request(180)
        .valign(gtk::Align::Start)
        .build();
    card.append(&button);
    card.append(&title);
    card.append(&meta);

    let ui = ui.clone();
    let id = game_id.to_string();
    let dirs = dirs.clone();
    let dialog = dialog.clone();
    let cover_row = cover_row.clone();
    let pick = item.pick.clone();
    button.connect_clicked(move |_| {
        let selected_kind = match &pick {
            PickerPick::Sgdb { kind, .. } => *kind,
            PickerPick::Candidate(_) => GridType::Static,
        };
        {
            let mut state = ui.state.borrow_mut();
            state.settings.cover_type = match selected_kind {
                GridType::Animated => CoverType::Animated,
                GridType::Static => CoverType::Static,
            };
            let _ = settings::save_settings(&state.dirs.settings_file(), &state.settings);
        }
        let tx = ui.tx.clone();
        let id = id.clone();
        let dirs = dirs.clone();
        let dialog = dialog.upgrade();
        let cover_row = cover_row.clone();
        let Some(game) = game_for_download(&ui, &id) else {
            return;
        };
        let pick = pick.clone();
        std::thread::spawn(move || {
            let (result, provider) = match pick {
                PickerPick::Sgdb {
                    grid,
                    kind,
                    api_key,
                } => (
                    covers::download_grid(&SgdbClient::new(api_key), &game, &grid, kind, &dirs)
                        .map_err(|error| error.to_string()),
                    ProviderKind::SteamGridDb,
                ),
                PickerPick::Candidate(candidate) => {
                    let provider = candidate.provider;
                    (
                        providers::download_candidate(&candidate, &game, &dirs)
                            .map_err(|error| error.to_string()),
                        provider,
                    )
                }
            };
            if let Ok(path) = &result {
                launcherx_core::cover_sources::record_manual_from(&dirs, &id, provider, path);
            }
            let _ = tx.send(Job::Cover {
                game_id: id,
                path: result.as_ref().ok().cloned(),
                error: result.err(),
            });
        });
        if let Some(dialog) = dialog {
            dialog.close();
        }
        if let Some(row) = cover_row.and_then(|row| row.upgrade()) {
            row.set_subtitle(i18n::tr(lang, "downloading_cover"));
        }
    });
    cursors::apply_tree(&card);
    flow.append(&card);
}

fn game_for_download(ui: &Rc<Ui>, game_id: &str) -> Option<Game> {
    ui.state.borrow().library.game(game_id).cloned()
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

pub fn open_settings(ui: Rc<Ui>) {
    let started = std::time::Instant::now();
    ui.pause_animations();
    let (settings, proton, dirs, lang) = {
        let state = ui.state.borrow();
        (
            state.settings.clone(),
            state.proton.clone(),
            state.dirs.clone(),
            i18n::resolve(state.settings.language.as_deref()),
        )
    };

    let dialog = adw::PreferencesDialog::builder()
        .title(i18n::tr(lang, "preferences"))
        .build();
    let page = adw::PreferencesPage::builder().build();

    let engine = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "engine"))
        .build();
    let mut options = vec![i18n::tr(lang, "auto_detect")];
    let labels: Vec<String> = proton.iter().map(ProtonInstallation::label).collect();
    options.extend(labels.iter().map(String::as_str));
    let proton_paths: Vec<PathBuf> = proton.iter().map(|item| item.path.clone()).collect();
    let selected = settings
        .proton_path
        .as_ref()
        .and_then(|path| proton_paths.iter().position(|item| item == path))
        .map(|index| index as u32 + 1)
        .unwrap_or(0);
    let proton_combo = combo_row(i18n::tr(lang, "global_proton"), &options, selected);
    proton_combo.connect_selected_notify({
        let ui = ui.clone();
        move |row| {
            let index = row.selected() as usize;
            ui.state.borrow_mut().settings.proton_path = index
                .checked_sub(1)
                .and_then(|index| proton_paths.get(index))
                .cloned();
            persist(&ui);
        }
    });
    engine.add(&proton_combo);

    let close_row = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "close_on_launch"))
        .active(settings.close_on_launch)
        .build();
    {
        let ui = ui.clone();
        close_row.connect_active_notify(move |row| {
            ui.state.borrow_mut().settings.close_on_launch = row.is_active();
            persist(&ui);
        });
    }
    engine.add(&close_row);

    let (env_row, env_entry) = described_entry(
        i18n::tr(lang, "global_env"),
        i18n::tr(lang, "global_env_desc"),
        &settings::env_to_text(&settings.global_env),
        i18n::tr(lang, "placeholder_env"),
    );
    {
        let ui = ui.clone();
        env_entry.connect_changed(move |entry| {
            // Ignore incomplete input while the user is still typing.
            if let Ok(env) = settings::parse_env_text(&entry.text()) {
                ui.state.borrow_mut().settings.global_env = env;
                persist(&ui);
            }
        });
    }
    engine.add(&env_row);
    page.add(&engine);

    let library_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "local_games"))
        .description(i18n::tr(lang, "game_folders_desc"))
        .build();
    let add_folder = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text(i18n::tr(lang, "add_folder"))
        .build();
    library_group.set_header_suffix(Some(&add_folder));
    let local_source_switch: Rc<RefCell<Option<glib::WeakRef<adw::SwitchRow>>>> =
        Rc::new(RefCell::new(None));
    let ui_add = ui.clone();
    let library_group_weak = library_group.downgrade();
    let local_switch_for_add = local_source_switch.clone();
    add_folder.connect_clicked(move |_| {
        let ui = ui_add.clone();
        let Some(group) = library_group_weak.upgrade() else {
            return;
        };
        let local_switch_for_add = local_switch_for_add.clone();
        let dialog = gtk::FileDialog::builder()
            .title("Select a folder containing games")
            .modal(true)
            .build();
        let parent = ui.window.clone();
        dialog.select_folder(Some(&parent), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result
                && let Some(path) = file.path()
            {
                let mut state = ui.state.borrow_mut();
                // Adding a folder is an explicit request to import local
                // games, even when the source switch was off before.
                state.settings.scan_local = true;
                state.settings.add_local_dir(&path);
                let paths = state.settings.local_library_dirs.clone();
                drop(state);
                persist(&ui);
                rebuild_folder_rows(&group, &paths, ui.clone());
                ui.setup_monitors();
                // Keep the visible switch in sync. Enabling it runs the normal
                // handler, which also scans; otherwise scan here.
                let switch = local_switch_for_add
                    .borrow()
                    .as_ref()
                    .and_then(|weak| weak.upgrade());
                let activated = switch.as_ref().is_some_and(|switch| {
                    if switch.is_active() {
                        false
                    } else {
                        switch.set_active(true);
                        true
                    }
                });
                if !activated {
                    ui.refresh_categories();
                    ui.start_scan();
                }
            }
        });
    });
    let folders = settings.local_library_dirs.clone();
    rebuild_folder_rows(&library_group, &folders, ui.clone());

    let prefix_row = action_row(
        i18n::tr(lang, "prefix_folder"),
        settings
            .local_prefix_dir
            .as_ref()
            .map(|path| path.display().to_string())
            .as_deref()
            .unwrap_or(i18n::tr(lang, "default_prefix")),
    );
    let prefix_pick = path_button(i18n::tr(lang, "choose"));
    let prefix_reset = path_button(i18n::tr(lang, "reset"));
    let prefix_row_weak = prefix_row.downgrade();
    let ui_pick = ui.clone();
    prefix_pick.connect_clicked(move |_| {
        let Some(row) = prefix_row_weak.upgrade() else {
            return;
        };
        let ui = ui_pick.clone();
        let dialog = gtk::FileDialog::builder()
            .title("Select the parent folder for local game prefixes")
            .modal(true)
            .build();
        let parent = ui.window.clone();
        dialog.select_folder(Some(&parent), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result
                && let Some(path) = file.path()
            {
                ui.state.borrow_mut().settings.local_prefix_dir = Some(path.clone());
                row.set_subtitle(&path.display().to_string());
                persist(&ui);
            }
        });
    });
    let prefix_row_weak = prefix_row.downgrade();
    let ui_reset = ui.clone();
    prefix_reset.connect_clicked(move |_| {
        ui_reset.state.borrow_mut().settings.local_prefix_dir = None;
        if let Some(row) = prefix_row_weak.upgrade() {
            row.set_subtitle(i18n::tr(lang, "default_prefix"));
        }
        persist(&ui_reset);
    });
    prefix_row.add_suffix(&prefix_pick);
    prefix_row.add_suffix(&prefix_reset);
    library_group.add(&prefix_row);
    page.add(&library_group);

    let components_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "windows_components"))
        .description(i18n::tr(lang, "windows_components_desc"))
        .build();
    let auto_winetricks = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "install_winetricks"))
        .subtitle(i18n::tr(lang, "install_winetricks_sub"))
        .active(settings.install_winetricks)
        .build();
    {
        let ui = ui.clone();
        auto_winetricks.connect_active_notify(move |row| {
            ui.state.borrow_mut().settings.install_winetricks = row.is_active();
            persist(&ui);
        });
    }
    components_group.add(&auto_winetricks);

    let preset_labels = [
        i18n::tr(lang, "winetricks_preset_none"),
        i18n::tr(lang, "winetricks_preset_minimal"),
        i18n::tr(lang, "winetricks_preset_common"),
        i18n::tr(lang, "winetricks_preset_moderate"),
        i18n::tr(lang, "winetricks_preset_aggressive"),
        i18n::tr(lang, "winetricks_preset_custom"),
    ];
    let preset_list = gtk::StringList::new(&preset_labels);
    let global_preset_row = adw::ComboRow::builder()
        .title(i18n::tr(lang, "winetricks_preset"))
        .subtitle(i18n::tr(lang, "winetricks_preset_sub"))
        .model(&preset_list)
        .selected(winetricks_preset_index(Some(&settings.winetricks_verbs)))
        .build();
    let (verbs_row, verbs_entry) = plain_entry(
        i18n::tr(lang, "winetricks_verbs"),
        &settings.winetricks_verbs,
        i18n::tr(lang, "placeholder_verbs"),
    );
    verbs_entry.set_tooltip_text(Some(i18n::tr(lang, "winetricks_verbs_sub")));
    let preset_handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
    let entry_handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
    {
        let ui = ui.clone();
        let verbs_entry = verbs_entry.clone();
        let entry_handler = entry_handler.clone();
        let id = global_preset_row.connect_selected_notify(move |row| {
            let entry_id = entry_handler.borrow();
            if let Some(id) = entry_id.as_ref() {
                verbs_entry.block_signal(id);
            }
            match row.selected() {
                0 => {
                    ui.state.borrow_mut().settings.winetricks_verbs.clear();
                    verbs_entry.set_text("");
                }
                selected => {
                    if let Some(preset) = selected
                        .checked_sub(1)
                        .and_then(|index| winetricks::Preset::ALL.get(index as usize))
                    {
                        ui.state.borrow_mut().settings.winetricks_verbs =
                            preset.verbs().to_string();
                        verbs_entry.set_text(preset.verbs());
                    }
                }
            }
            if let Some(id) = entry_id.as_ref() {
                verbs_entry.unblock_signal(id);
            }
            persist(&ui);
        });
        *preset_handler.borrow_mut() = Some(id);
    }
    {
        let ui = ui.clone();
        let global_preset_row = global_preset_row.clone();
        let preset_handler = preset_handler.clone();
        let id = verbs_entry.connect_changed(move |entry| {
            let text = entry.text().trim().to_string();
            ui.state.borrow_mut().settings.winetricks_verbs = text.clone();
            let combo_id = preset_handler.borrow();
            if let Some(id) = combo_id.as_ref() {
                global_preset_row.block_signal(id);
            }
            global_preset_row.set_selected(winetricks_preset_index(if text.is_empty() {
                None
            } else {
                Some(&text)
            }));
            if let Some(id) = combo_id.as_ref() {
                global_preset_row.unblock_signal(id);
            }
            persist(&ui);
        });
        *entry_handler.borrow_mut() = Some(id);
    }
    components_group.add(&global_preset_row);
    components_group.add(&verbs_row);

    page.add(&components_group);

    let sources = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "sources"))
        .build();
    for (title, key) in [
        (i18n::tr(lang, "steam"), 0),
        (i18n::tr(lang, "epic"), 1),
        (i18n::tr(lang, "local"), 2),
    ] {
        let active = match key {
            0 => settings.scan_steam,
            1 => settings.scan_epic,
            _ => settings.scan_local,
        };
        let switch = adw::SwitchRow::builder()
            .title(title)
            .active(active)
            .build();
        if key == 2 {
            *local_source_switch.borrow_mut() = Some(switch.downgrade());
        }
        let ui = ui.clone();
        switch.connect_active_notify(move |row| {
            let active = row.is_active();
            {
                let mut state = ui.state.borrow_mut();
                match key {
                    0 => state.settings.scan_steam = active,
                    1 => state.settings.scan_epic = active,
                    _ => state.settings.scan_local = active,
                }
            }
            persist(&ui);
            // Selecting the row rebuilds the grid with the surviving filter.
            ui.refresh_categories();
            // A source that was just enabled should appear without asking the
            // user to press reload as well.
            if active {
                ui.start_scan();
            }
        });
        sources.add(&switch);
    }
    page.add(&sources);

    let cover_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "covers_group"))
        .build();
    let animated_switch = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "animated_covers"))
        .active(settings.cover_type == CoverType::Animated)
        .build();
    {
        let ui = ui.clone();
        animated_switch.connect_active_notify(move |row| {
            let kind = if row.is_active() {
                CoverType::Animated
            } else {
                CoverType::Static
            };
            {
                let mut state = ui.state.borrow_mut();
                let dirs = state.dirs.clone();
                state.settings.cover_type = kind;
                sync_covers(&dirs, &mut state.library, kind);
                let _ = state.library.save();
            }
            persist(&ui);
            ui.reload_all_covers();
        });
    }
    cover_group.add(&animated_switch);

    // Base cover width for the desktop grid. Big Picture keeps its own sizing.
    let size_labels = [
        i18n::tr(lang, "size_tiny"),
        i18n::tr(lang, "size_small"),
        i18n::tr(lang, "size_medium"),
        i18n::tr(lang, "size_large"),
        i18n::tr(lang, "size_huge"),
        i18n::tr(lang, "size_colossal"),
    ];
    let size_model = gtk::StringList::new(&size_labels);
    let size_row = adw::ComboRow::builder()
        .title(i18n::tr(lang, "cover_size"))
        .model(&size_model)
        .selected(settings.cover_size.index() as u32)
        .build();
    {
        let ui = ui.clone();
        size_row.connect_selected_notify(move |row| {
            use launcherx_core::settings::CoverSize;
            let size = CoverSize::from_index(row.selected() as usize).unwrap_or_default();
            let previous = ui.state.borrow().settings.cover_size;
            ui.state.borrow_mut().settings.cover_size = size;
            persist(&ui);
            ui.apply_cover_size();
            if crate::widgets::cover_dims(previous) != crate::widgets::cover_dims(size) {
                // The canonical thumbnail bucket changed: reload the visible
                // tiles at the new resolution instead of upscaling the old one.
                ui.reload_all_covers();
            }
        });
    }
    cover_group.add(&size_row);

    // Two adjacent actions with different reach. "Missing" is the safe one;
    // "all" re-searches everything and removes covers no source can find any
    // more, which is how a disabled provider leaves the cache.
    let refresh_row = adw::ActionRow::builder()
        .title(i18n::tr(lang, "cover_refresh_title"))
        .build();
    let refresh_actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let missing_button = cover_action_button(
        "view-refresh-symbolic",
        i18n::tr(lang, "cover_refresh_missing"),
        i18n::tr(lang, "cover_refresh_missing_tip"),
    );
    {
        let ui = ui.clone();
        missing_button.connect_clicked(move |_| ui.refresh_missing_covers());
    }
    let all_button = cover_action_button(
        "software-update-available-symbolic",
        i18n::tr(lang, "cover_refresh_all"),
        i18n::tr(lang, "cover_refresh_all_tip"),
    );
    {
        let ui = ui.clone();
        let parent = page.clone();
        all_button.connect_clicked(move |_| {
            let alert = adw::AlertDialog::builder()
                .heading(i18n::tr(
                    i18n::resolve(ui.state.borrow().settings.language.as_deref()),
                    "cover_refresh_all_q",
                ))
                .body(i18n::tr(
                    i18n::resolve(ui.state.borrow().settings.language.as_deref()),
                    "cover_refresh_all_body",
                ))
                .default_response("cancel")
                .close_response("cancel")
                .build();
            let lang = i18n::resolve(ui.state.borrow().settings.language.as_deref());
            alert.add_response("cancel", i18n::tr(lang, "cancel"));
            alert.add_response("refresh", i18n::tr(lang, "cover_refresh_all"));
            alert.set_response_appearance("refresh", adw::ResponseAppearance::Destructive);
            let ui = ui.clone();
            alert.connect_response(None, move |_, response| {
                if response == "refresh" {
                    ui.refresh_covers();
                }
            });
            cursors::apply_on_map(&alert);
            alert.present(Some(&parent));
        });
    }
    refresh_actions.append(&missing_button);
    refresh_actions.append(&all_button);
    refresh_row.add_suffix(&refresh_actions);
    cover_group.add(&refresh_row);

    rebuild_provider_rows(&cover_group, &ui);
    page.add(&cover_group);

    // Interface: language selector.
    let interface_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "language"))
        .build();
    let lang_list = gtk::StringList::new(&[
        i18n::tr(lang, "system_default"),
        i18n::tr(lang, "english"),
        i18n::tr(lang, "italian"),
    ]);
    let lang_selected = match settings.language.as_deref() {
        Some("it") => 2,
        Some("en") => 1,
        _ => 0,
    };
    let lang_combo = adw::ComboRow::builder()
        .title(i18n::tr(lang, "language"))
        .model(&lang_list)
        .selected(lang_selected)
        .build();
    {
        let ui = ui.clone();
        lang_combo.connect_selected_notify(move |row| {
            let value = match row.selected() {
                1 => Some("en".to_string()),
                2 => Some("it".to_string()),
                _ => None,
            };
            ui.state.borrow_mut().settings.language = value;
            persist(&ui);
        });
    }
    interface_group.add(&lang_combo);
    page.add(&interface_group);

    dialog.add(&page);
    fill_preferences_page(page.upcast_ref());
    let ui_close = ui.clone();
    dialog.connect_closed(move |_| {
        persist(&ui_close);
        ui_close.resume_animations();
    });
    let (proton_count, library_count) = {
        let state = ui.state.borrow();
        (state.proton.len(), state.library.games().len())
    };
    tracing::debug!(
        "settings opened with {proton_count} Proton installs and {library_count} games in {}",
        dirs.config_dir.display()
    );
    cursors::apply_on_map(&dialog);
    dialog.present(Some(&ui.window));
    tracing::debug!("preferences built in {:?}", started.elapsed());
}

fn clear_folder_rows(group: &adw::PreferencesGroup) {
    let mut rows = Vec::new();
    collect_folder_rows(group.upcast_ref(), &mut rows);
    for row in rows {
        group.remove(&row);
    }
}

fn collect_folder_rows(widget: &gtk::Widget, out: &mut Vec<adw::ActionRow>) {
    let mut child = widget.first_child();
    while let Some(next) = child {
        if let Ok(row) = next.clone().downcast::<adw::ActionRow>()
            && row.has_css_class("folder-row")
        {
            out.push(row);
        }
        collect_folder_rows(&next, out);
        child = next.next_sibling();
    }
}

fn rebuild_folder_rows(group: &adw::PreferencesGroup, paths: &[PathBuf], ui: Rc<Ui>) {
    // AdwPreferencesGroup keeps rows inside an internal list box, so they are
    // not direct children: a flat `first_child()` walk found none and old rows
    // stayed on screen (and multiplied) when a folder was removed. Collect the
    // marked rows recursively; the prefix row in the same group has no marker.
    clear_folder_rows(group);
    for path in paths {
        let row = action_row("", &path.display().to_string());
        let lang = i18n::resolve(ui.state.borrow().settings.language.as_deref());
        row.set_title(
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(i18n::tr(lang, "games_folder")),
        );
        row.add_css_class("folder-row");
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(i18n::tr(lang, "remove_folder"))
            .valign(gtk::Align::Center)
            .build();
        row.add_suffix(&remove);
        let ui = ui.clone();
        let path = path.clone();
        let group_weak = group.downgrade();
        remove.connect_clicked(move |_| {
            let mut state = ui.state.borrow_mut();
            state.settings.remove_local_dir(&path);
            let roots = state.settings.local_library_dirs.clone();
            let _ = state.library.prune_missing_local(&roots);
            let _ = state.library.save();
            let paths = state.settings.local_library_dirs.clone();
            drop(state);
            persist(&ui);
            if let Some(group) = group_weak.upgrade() {
                rebuild_folder_rows(&group, &paths, ui.clone());
            }
            ui.setup_monitors();
            ui.rebuild();
            // Pruning can remove a local game whose folder disappeared: its
            // generated desktop entry must go too.
            ui.sync_desktop_entries();
        });
        group.add(&row);
    }
    cursors::apply_tree(group);
}

#[derive(Debug, Clone, Copy)]
enum ProviderField {
    ApiKey,
    ClientId,
    ClientSecret,
    Username,
    Password,
}

fn move_provider(ui: &Rc<Ui>, from: usize, direction: isize) {
    let mut state = ui.state.borrow_mut();
    let providers = &mut state.settings.providers;
    let to = from as isize + direction;
    if to >= 0 && (to as usize) < providers.len() {
        providers.swap(from, to as usize);
    }
}

/// A small labelled button for the cover actions: the icon alone was not
/// telling the two actions apart.
fn cover_action_button(icon: &str, label: &str, tooltip: &str) -> gtk::Button {
    let content = adw::ButtonContent::builder()
        .icon_name(icon)
        .label(label)
        .build();
    gtk::Button::builder()
        .child(&content)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .build()
}

fn provider_kind_from_label(label: &str) -> Option<ProviderKind> {
    launcherx_core::providers::SUPPORTED_PROVIDERS
        .into_iter()
        .find(|kind| kind.label() == label)
}

fn provider_entry(
    expander: &adw::ExpanderRow,
    title: &str,
    description: &str,
    value: &str,
    kind: ProviderKind,
    field: ProviderField,
    ui: &Rc<Ui>,
) {
    let lang = ui.lang();
    let placeholder = match field {
        ProviderField::ApiKey => i18n::tr(lang, "placeholder_api_key"),
        ProviderField::ClientId => i18n::tr(lang, "placeholder_client_id"),
        ProviderField::ClientSecret => i18n::tr(lang, "placeholder_client_secret"),
        ProviderField::Username => i18n::tr(lang, "placeholder_username"),
        ProviderField::Password => i18n::tr(lang, "placeholder_password"),
    };
    let (row, entry) = described_entry(title, description, value, placeholder);
    if matches!(
        field,
        ProviderField::ApiKey | ProviderField::ClientSecret | ProviderField::Password
    ) {
        entry.set_input_purpose(gtk::InputPurpose::Password);
    }
    let ui = ui.clone();
    entry.connect_changed(move |entry| {
        let mut state = ui.state.borrow_mut();
        if let Some(cfg) = state
            .settings
            .providers
            .iter_mut()
            .find(|cfg| cfg.kind == kind)
        {
            match field {
                ProviderField::ApiKey => cfg.api_key = entry.text().to_string(),
                ProviderField::ClientId => cfg.client_id = entry.text().to_string(),
                ProviderField::ClientSecret => cfg.client_secret = entry.text().to_string(),
                ProviderField::Username => cfg.username = entry.text().to_string(),
                ProviderField::Password => cfg.password = entry.text().to_string(),
            }
        }
        if kind == ProviderKind::SteamGridDb && matches!(field, ProviderField::ApiKey) {
            state.settings.sgdb_api_key = entry.text().to_string();
        }
        drop(state);
        persist(&ui);
    });
    expander.add_row(&row);
}

fn collect_provider_rows(widget: &gtk::Widget, rows: &mut Vec<gtk::Widget>) {
    if widget.has_css_class("provider-row") {
        rows.push(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        let sibling = next.next_sibling();
        collect_provider_rows(&next, rows);
        child = sibling;
    }
}

fn clear_provider_rows(group: &adw::PreferencesGroup) {
    // AdwPreferencesGroup nests rows inside an internal list box, so walking
    // only its direct children misses every row and causes duplicates.
    let mut rows = Vec::new();
    if let Some(root) = group.first_child() {
        collect_provider_rows(&root, &mut rows);
    }
    for row in rows {
        group.remove(&row);
    }
}

fn rebuild_provider_rows(group: &adw::PreferencesGroup, ui: &Rc<Ui>) {
    // Remove exactly the rows created by this function. Using a CSS marker is
    // safer than a downcast because it also removes any stale row even if its
    // concrete type changes later.
    clear_provider_rows(group);

    let configs: Vec<ProviderConfig> = ui.state.borrow().settings.providers.clone();
    let lang = i18n::resolve(ui.state.borrow().settings.language.as_deref());
    for (index, cfg) in configs.iter().enumerate() {
        let expander = adw::ExpanderRow::builder()
            .title(cfg.kind.label())
            .subtitle(if cfg.enabled {
                i18n::tr(lang, "provider_enabled")
            } else {
                i18n::tr(lang, "provider_disabled")
            })
            .build();
        expander.add_css_class("provider-row");
        let handle = gtk::Image::from_icon_name("list-drag-handle-symbolic");
        handle.set_tooltip_text(Some(i18n::tr(lang, "drag_to_reorder")));
        handle.set_cursor_from_name(Some("pointer"));
        expander.add_prefix(&handle);

        let switch = gtk::Switch::builder()
            .active(cfg.enabled)
            .valign(gtk::Align::Center)
            .build();
        {
            let ui = ui.clone();
            let kind = cfg.kind;
            let row = expander.downgrade();
            switch.connect_active_notify(move |toggle| {
                if let Some(config) = ui
                    .state
                    .borrow_mut()
                    .settings
                    .providers
                    .iter_mut()
                    .find(|config| config.kind == kind)
                {
                    config.enabled = toggle.is_active();
                }
                if let Some(row) = row.upgrade() {
                    row.set_subtitle(if toggle.is_active() {
                        i18n::tr(ui.lang(), "provider_enabled")
                    } else {
                        i18n::tr(ui.lang(), "provider_disabled")
                    });
                }
                persist(&ui);
            });
        }
        expander.add_suffix(&switch);

        for (icon, tooltip, direction) in [
            ("go-up-symbolic", i18n::tr(lang, "move_up"), -1),
            ("go-down-symbolic", i18n::tr(lang, "move_down"), 1),
        ] {
            let button = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .valign(gtk::Align::Center)
                .build();
            let ui = ui.clone();
            let group = group.downgrade();
            button.connect_clicked(move |_| {
                move_provider(&ui, index, direction);
                persist(&ui);
                if let Some(group) = group.upgrade() {
                    rebuild_provider_rows(&group, &ui);
                }
            });
            expander.add_suffix(&button);
        }

        // Drag the handle onto another provider to reorder it. The state is
        // updated first, then the whole list is rebuilt from that state, which
        // keeps exactly one visible row per provider.
        {
            let source = gtk::DragSource::new();
            source.set_actions(gtk::gdk::DragAction::MOVE);
            let label = cfg.kind.label().to_string();
            source.connect_prepare(move |_, _, _| {
                Some(gtk::gdk::ContentProvider::for_value(&label.to_value()))
            });
            handle.add_controller(source);
        }
        {
            let target = gtk::DropTarget::new(glib::Type::STRING, gtk::gdk::DragAction::MOVE);
            let ui = ui.clone();
            let target_kind = cfg.kind;
            let group = group.downgrade();
            target.connect_drop(move |_, value, _, _| {
                let Ok(label) = value.get::<String>() else {
                    return false;
                };
                let Some(source_kind) = provider_kind_from_label(&label) else {
                    return false;
                };
                let moved = {
                    let mut state = ui.state.borrow_mut();
                    launcherx_core::providers::reorder_provider(
                        &mut state.settings.providers,
                        source_kind,
                        target_kind,
                    )
                };
                if moved {
                    persist(&ui);
                    // Rebuilding destroys the drop target itself, so defer it
                    // until the drop signal has completed.
                    let ui = ui.clone();
                    let group = group.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_millis(0), move || {
                        if let Some(group) = group.upgrade() {
                            rebuild_provider_rows(&group, &ui);
                        }
                    });
                }
                moved
            });
            expander.add_controller(target);
        }

        let test = gtk::Button::builder()
            .label(i18n::tr(lang, "test"))
            .valign(gtk::Align::Center)
            .build();
        {
            let ui = ui.clone();
            let kind = cfg.kind;
            test.connect_clicked(move |_| {
                let service = ui.status_service.clone();
                let config = ui
                    .state
                    .borrow()
                    .settings
                    .providers
                    .iter()
                    .find(|config| config.kind == kind)
                    .cloned();
                let Some(config) = config else {
                    service.notify(
                        crate::status::StatusLevel::Error,
                        i18n::fill(
                            ui.lang(),
                            "status_provider_not_configured",
                            &[("provider", kind.label())],
                        ),
                    );
                    return;
                };
                std::thread::spawn(move || {
                    let result = launcherx_core::providers::test_connection(&config);
                    match result {
                        Ok(summary) => service.notify(
                            crate::status::StatusLevel::Info,
                            format!("{}: {summary}", config.kind.label()),
                        ),
                        Err(error) => service.notify(
                            crate::status::StatusLevel::Error,
                            format!("{}: {error}", config.kind.label()),
                        ),
                    }
                });
            });
        }
        expander.add_suffix(&test);

        match cfg.kind {
            ProviderKind::LaunchBox => {}
            ProviderKind::Steam => {
                let note = adw::ActionRow::builder()
                    .title(i18n::tr(lang, "steam_provider_note"))
                    .subtitle(i18n::tr(lang, "steam_provider_note_desc"))
                    .activatable(false)
                    .build();
                expander.add_row(&note);
            }
            ProviderKind::Igdb => {
                provider_entry(
                    &expander,
                    "Client ID",
                    i18n::tr(lang, "igdb_client_id_desc"),
                    &cfg.client_id,
                    cfg.kind,
                    ProviderField::ClientId,
                    ui,
                );
                provider_entry(
                    &expander,
                    "Client Secret",
                    i18n::tr(lang, "igdb_client_secret_desc"),
                    &cfg.client_secret,
                    cfg.kind,
                    ProviderField::ClientSecret,
                    ui,
                );
            }
            ProviderKind::ScreenScraper => {
                provider_entry(
                    &expander,
                    "Developer ID (devid)",
                    i18n::tr(lang, "screenscraper_devid_desc"),
                    &cfg.client_id,
                    cfg.kind,
                    ProviderField::ClientId,
                    ui,
                );
                provider_entry(
                    &expander,
                    "Developer password (devpassword)",
                    i18n::tr(lang, "screenscraper_devpassword_desc"),
                    &cfg.client_secret,
                    cfg.kind,
                    ProviderField::ClientSecret,
                    ui,
                );
                provider_entry(
                    &expander,
                    "ScreenScraper username (optional)",
                    i18n::tr(lang, "screenscraper_user_desc"),
                    &cfg.username,
                    cfg.kind,
                    ProviderField::Username,
                    ui,
                );
                provider_entry(
                    &expander,
                    "ScreenScraper password (optional)",
                    i18n::tr(lang, "screenscraper_password_desc"),
                    &cfg.password,
                    cfg.kind,
                    ProviderField::Password,
                    ui,
                );
            }
            ProviderKind::SteamGridDb => provider_entry(
                &expander,
                "API key",
                i18n::tr(lang, "sgdb_key_desc"),
                &cfg.api_key,
                cfg.kind,
                ProviderField::ApiKey,
                ui,
            ),
            ProviderKind::Rawg => provider_entry(
                &expander,
                "API key",
                i18n::tr(lang, "rawg_key_desc"),
                &cfg.api_key,
                cfg.kind,
                ProviderField::ApiKey,
                ui,
            ),
            ProviderKind::TheGamesDb => provider_entry(
                &expander,
                "API key",
                i18n::tr(lang, "tgdb_key_desc"),
                &cfg.api_key,
                cfg.kind,
                ProviderField::ApiKey,
                ui,
            ),
            ProviderKind::MobyGames => provider_entry(
                &expander,
                "API key",
                i18n::tr(lang, "moby_key_desc"),
                &cfg.api_key,
                cfg.kind,
                ProviderField::ApiKey,
                ui,
            ),
        }

        group.add(&expander);
    }
    cursors::apply_tree(group);
}

fn sync_covers(dirs: &AppDirs, library: &mut launcherx_core::library::Library, kind: CoverType) {
    let wanted = match kind {
        CoverType::Static => "static",
        CoverType::Animated => "animated",
    };
    // Scan the covers directory once instead of once per game.
    let mut by_slug: HashMap<String, PathBuf> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(dirs.covers_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some((stem, _extension)) = name.rsplit_once('.') else {
                continue;
            };
            let Some(slug) = stem.strip_suffix(&format!("-{wanted}")) else {
                continue;
            };
            by_slug.insert(slug.to_string(), entry.path());
        }
    }
    for game in library.games_mut() {
        if let Some(path) = by_slug.get(&util::slugify(&game.id)) {
            game.cover = Some(path.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GTK can only be initialized once, on a single thread, so every widget
    // rebuild check lives in this one test instead of several parallel ones.
    #[test]
    fn preference_rows_are_rebuilt_without_duplicates() {
        if gtk::init().is_err() {
            return;
        }

        let group = adw::PreferencesGroup::new();
        let count = |group: &adw::PreferencesGroup| {
            let mut rows = Vec::new();
            if let Some(root) = group.first_child() {
                collect_provider_rows(&root, &mut rows);
            }
            rows.len()
        };
        for _ in 0..5 {
            for _ in 0..7 {
                let row = adw::ExpanderRow::new();
                row.add_css_class("provider-row");
                group.add(&row);
            }
            clear_provider_rows(&group);
            assert_eq!(count(&group), 0);
        }
        for _ in 0..7 {
            let row = adw::ExpanderRow::new();
            row.add_css_class("provider-row");
            group.add(&row);
        }
        assert_eq!(count(&group), 7);
        clear_provider_rows(&group);
        assert_eq!(count(&group), 0);

        // Regression: AdwPreferencesGroup nests rows in an internal list box,
        // so a flat first_child walk found none and removed folders stayed.
        let folders = adw::PreferencesGroup::new();
        let prefix = adw::ActionRow::new();
        prefix.add_css_class("prefix-row");
        folders.add(&prefix);
        for _ in 0..3 {
            let row = adw::ActionRow::new();
            row.add_css_class("folder-row");
            folders.add(&row);
        }
        let folder_count = |group: &adw::PreferencesGroup| {
            let mut rows = Vec::new();
            collect_folder_rows(group.upcast_ref(), &mut rows);
            rows.len()
        };
        assert_eq!(folder_count(&folders), 3);
        clear_folder_rows(&folders);
        assert_eq!(folder_count(&folders), 0);
        let mut walk = Vec::new();
        collect_all_action_rows(folders.upcast_ref(), &mut walk);
        assert_eq!(walk.len(), 1);
        assert!(walk[0].has_css_class("prefix-row"));
    }

    fn collect_all_action_rows(widget: &gtk::Widget, out: &mut Vec<adw::ActionRow>) {
        let mut child = widget.first_child();
        while let Some(next) = child {
            if let Ok(row) = next.clone().downcast::<adw::ActionRow>() {
                out.push(row);
            }
            collect_all_action_rows(&next, out);
            child = next.next_sibling();
        }
    }

    #[test]
    fn cover_refresh_follows_display_name_only_without_independent_title() {
        assert!(cover_refresh_due(true, false, false));
        assert!(!cover_refresh_due(true, false, true));
        assert!(cover_refresh_due(false, true, true));
        assert!(!cover_refresh_due(false, false, true));
    }
}
