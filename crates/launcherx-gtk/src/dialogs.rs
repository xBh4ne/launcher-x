// SPDX-License-Identifier: GPL-3.0-or-later

//! Game editor, cover picker and preferences dialogs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;

use launcherx_core::covers;
use launcherx_core::i18n::{self, Lang};
use launcherx_core::launch::LaunchPlan;
use launcherx_core::model::{Game, LaunchMode, meta};
use launcherx_core::paths::AppDirs;
use launcherx_core::proton::ProtonInstallation;
use launcherx_core::providers::{ProviderConfig, ProviderKind};
use launcherx_core::settings::{self, CoverType, EpicLaunchMode};
use launcherx_core::sgdb::{Grid, GridType, SgdbClient};
use launcherx_core::util;

use crate::app::Ui;
use crate::jobs::Job;

fn persist(ui: &Ui) {
    let state = ui.state.borrow();
    if let Err(error) = settings::save_settings(&state.dirs.settings_file(), &state.settings) {
        tracing::error!("could not save settings: {error}");
    }
}

fn entry_row(title: &str, text: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).text(text).build()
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
    if folder {
        dialog.select_folder(
            None::<&gtk::Window>,
            gio::Cancellable::NONE,
            move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    callback(path);
                }
            },
        );
    } else {
        dialog.open(Some(&ui.window), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result
                && let Some(path) = file.path()
            {
                callback(path);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Game editor
// ---------------------------------------------------------------------------

type EditorSave = Rc<dyn Fn()>;

pub fn open_editor(ui: Rc<Ui>, game_id: &str) {
    let state = ui.state.borrow();
    let Some(game) = state.library.game(game_id).cloned() else {
        return;
    };
    let proton = state.proton.clone();
    let dirs = state.dirs.clone();
    let lang = i18n::resolve(state.settings.language.as_deref());
    drop(state);

    let dialog = adw::PreferencesDialog::builder()
        .title(game.name.as_str())
        .build();
    let page = adw::PreferencesPage::builder().build();

    // Filled in once all fields exist; path pickers call it after choosing.
    let save_holder: Rc<RefCell<Option<EditorSave>>> = Rc::new(RefCell::new(None));

    let general = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "game"))
        .build();
    let name_row = entry_row(i18n::tr(lang, "name"), &game.name);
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
    exe_pick.connect_clicked(move |_| {
        let row = exe_row_weak.upgrade().unwrap();
        let value = exe_value_weak.clone();
        let ui = ui_weak.clone();
        let holder = holder.clone();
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
            },
        );
    });
    general.add(&exe_row);

    let args_row = entry_row(i18n::tr(lang, "arguments"), &game.arguments);
    general.add(&args_row);

    let workdir_value = Rc::new(RefCell::new(game.working_dir.clone()));
    let workdir_row = action_row(
        i18n::tr(lang, "working_directory"),
        game.working_dir
            .as_ref()
            .map(|path| path.display().to_string())
            .as_deref()
            .unwrap_or(i18n::tr(lang, "executable_directory")),
    );
    let workdir_pick = path_button(i18n::tr(lang, "choose"));
    workdir_row.add_suffix(&workdir_pick);
    let workdir_row_weak = workdir_row.downgrade();
    let workdir_value_weak = workdir_value.clone();
    let ui_for_workdir = ui.clone();
    let holder = save_holder.clone();
    workdir_pick.connect_clicked(move |_| {
        let row = workdir_row_weak.upgrade().unwrap();
        let value = workdir_value_weak.clone();
        let ui = ui_for_workdir.clone();
        let holder = holder.clone();
        file_chooser(ui, "Select the working directory", true, move |path| {
            row.set_subtitle(&path.display().to_string());
            *value.borrow_mut() = Some(path);
            if let Some(save) = holder.borrow().as_ref() {
                save();
            }
        });
    });
    general.add(&workdir_row);

    let modes = [
        LaunchMode::Steam,
        LaunchMode::Epic,
        LaunchMode::Umu,
        LaunchMode::Native,
    ];
    let labels: Vec<&str> = modes.iter().map(|mode| mode.label()).collect();
    let mode_index = modes
        .iter()
        .position(|mode| *mode == game.launch_mode)
        .unwrap_or(2) as u32;
    let mode_combo = combo_row(i18n::tr(lang, "launch_with"), &labels, mode_index);
    general.add(&mode_combo);

    let preview = LaunchPlan::build(&game, &ui.state.borrow().settings, &dirs)
        .map(|plan| plan.command_line())
        .unwrap_or_else(|error| format!("Not available: {error}"));
    let command_row = action_row(i18n::tr(lang, "command_preview"), &preview);
    general.add(&command_row);
    page.add(&general);

    let proton_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "proton_and_wine"))
        .build();
    let installed: Vec<PathBuf> = proton.iter().map(|item| item.path.clone()).collect();
    let mut options = vec![i18n::tr(lang, "auto_detect")];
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
    let prefix_row_weak = prefix_row.downgrade();
    let prefix_value_weak = prefix_value.clone();
    let ui_for_prefix = ui.clone();
    let holder = save_holder.clone();
    prefix_pick.connect_clicked(move |_| {
        let row = prefix_row_weak.upgrade().unwrap();
        let value = prefix_value_weak.clone();
        let ui = ui_for_prefix.clone();
        let holder = holder.clone();
        file_chooser(ui, "Select the WINEPREFIX directory", true, move |path| {
            row.set_subtitle(&path.display().to_string());
            *value.borrow_mut() = Some(path);
            if let Some(save) = holder.borrow().as_ref() {
                save();
            }
        });
    });
    proton_group.add(&prefix_row);

    let env_row = entry_row(
        i18n::tr(lang, "environment_variables"),
        &settings::env_to_text(&game.env),
    );
    proton_group.add(&env_row);
    let overrides_row = entry_row(i18n::tr(lang, "extra_winedlloverrides"), &game.overrides);
    proton_group.add(&overrides_row);
    page.add(&proton_group);

    let fix_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "online_fix"))
        .description(i18n::tr(lang, "online_fix_desc"))
        .build();
    let fix_switch = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "enable_online_fix"))
        .subtitle(i18n::tr(lang, "enable_online_fix_sub"))
        .active(game.online_fix)
        .build();
    fix_group.add(&fix_switch);

    let dlls = game
        .meta
        .get(meta::FIX_DLLS)
        .and_then(|value| value.as_array())
        .map(|array| {
            array
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let fix_appid = game
        .meta
        .get("onlinefix_app_id")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let fix_info = action_row(
        i18n::tr(lang, "detected_files"),
        if dlls.is_empty() {
            i18n::tr(lang, "no_fix_files")
        } else {
            &dlls
        },
    );
    fix_info.set_subtitle(&format!(
        "AppID: {}{}",
        if fix_appid.is_empty() {
            "unknown"
        } else {
            fix_appid
        },
        if dlls.is_empty() {
            String::new()
        } else {
            format!(" · DLLs: {dlls}")
        }
    ));
    fix_group.add(&fix_info);
    page.add(&fix_group);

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

    let delete_row = action_row(
        i18n::tr(lang, "remove_from_library"),
        i18n::tr(lang, "remove_from_library_sub"),
    );
    let delete_button = gtk::Button::builder()
        .label(i18n::tr(lang, "remove"))
        .css_classes(["destructive-action"])
        .valign(gtk::Align::Center)
        .build();
    delete_row.add_suffix(&delete_button);
    let ui_weak = ui.clone();
    let game_id_owned = game.id.clone();
    let name_owned = game.name.clone();
    let dialog_weak = dialog.downgrade();
    let dialog_for_present = dialog_weak.clone();
    delete_button.connect_clicked(move |_| {
        let body = match i18n::resolve(ui_weak.state.borrow().settings.language.as_deref()) {
            Lang::It => {
                format!("'{name_owned}' verrà nascosto dalla libreria. I file restano sul disco.")
            }
            Lang::En => {
                format!("'{name_owned}' will be hidden from the library. Its files stay on disk.")
            }
        };
        let alert = adw::AlertDialog::builder()
            .heading(i18n::tr(
                i18n::resolve(ui_weak.state.borrow().settings.language.as_deref()),
                "remove_game_q",
            ))
            .body(body)
            .build();
        alert.add_responses(&[
            ("cancel", i18n::tr(lang, "cancel")),
            ("remove", i18n::tr(lang, "remove")),
        ]);
        alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let ui = ui_weak.clone();
        let id = game_id_owned.clone();
        let dialog_weak = dialog_weak.clone();
        alert.connect_response(None, move |_, response| {
            if response == "remove" {
                let mut state = ui.state.borrow_mut();
                state.library.remove(&id);
                let _ = state.library.save();
                drop(state);
                ui.rebuild();
                ui.sync_desktop_entries();
                if let Some(dialog) = dialog_weak.upgrade() {
                    let _ = dialog.close();
                }
            }
        });
        if let Some(dialog) = dialog_for_present.upgrade() {
            alert.present(Some(&dialog));
        }
    });
    actions.add(&delete_row);
    page.add(&actions);
    dialog.add(&page);

    // Autosave: persist as soon as a field is applied or a switch toggled.
    let save: EditorSave = Rc::new({
        let ui = ui.clone();
        let game_id = game_id.to_string();
        let name_row = name_row.clone();
        let args_row = args_row.clone();
        let env_row = env_row.clone();
        let overrides_row = overrides_row.clone();
        let mode_combo = mode_combo.clone();
        let proton_combo = proton_combo.clone();
        let installed = installed.clone();
        let exe_value = exe_value.clone();
        let workdir_value = workdir_value.clone();
        let prefix_value = prefix_value.clone();
        let fix_switch = fix_switch.clone();
        move || {
            let env = match settings::parse_env_text(&env_row.text()) {
                Ok(env) => env,
                Err(error) => {
                    let message =
                        match i18n::resolve(ui.state.borrow().settings.language.as_deref()) {
                            Lang::It => format!("Variabili d'ambiente non valide: {error}"),
                            Lang::En => format!("Invalid environment variables: {error}"),
                        };
                    ui.toast(&message);
                    return;
                }
            };
            let name = name_row.text().to_string();
            let mode = modes[mode_combo.selected() as usize];
            let proton_selected = proton_combo.selected() as usize;
            let proton_path = proton_selected
                .checked_sub(1)
                .and_then(|index| installed.get(index))
                .cloned();
            let mut state = ui.state.borrow_mut();
            if let Some(game) = state.library.game_mut(&game_id) {
                if !name.trim().is_empty() {
                    game.name = name;
                }
                if game.meta_path(meta::ROOT).is_some() {
                    game.meta
                        .insert(meta::CUSTOM_NAME.into(), serde_json::Value::Bool(true));
                }
                game.arguments = args_row.text().to_string();
                game.launch_mode = mode;
                game.meta
                    .insert("launch_mode_user_set".into(), serde_json::Value::Bool(true));
                game.executable = exe_value.borrow().clone();
                game.working_dir = workdir_value.borrow().clone();
                game.proton = proton_path;
                game.prefix = prefix_value.borrow().clone();
                game.env = env;
                game.overrides = overrides_row.text().to_string();
                game.online_fix = fix_switch.is_active();
                game.meta
                    .insert("online_fix_user_set".into(), serde_json::Value::Bool(true));
                let _ = state.library.save();
            }
            drop(state);
            ui.update_tile(&game_id);
        }
    });
    *save_holder.borrow_mut() = Some(save.clone());

    for row in [&name_row, &args_row, &env_row, &overrides_row] {
        let save_apply = save.clone();
        row.connect_apply(move |_| save_apply());
        let focus = gtk::EventControllerFocus::new();
        let save_focus = save.clone();
        focus.connect_leave(move |_| save_focus());
        row.add_controller(focus);
    }
    {
        let save = save.clone();
        mode_combo.connect_selected_notify(move |_| save());
    }
    {
        let save = save.clone();
        proton_combo.connect_selected_notify(move |_| save());
    }
    {
        let save = save.clone();
        fix_switch.connect_active_notify(move |_| save());
    }

    dialog.present(Some(&ui.window));
}

// ---------------------------------------------------------------------------
// Cover picker
// ---------------------------------------------------------------------------

type ThumbMessage = (u32, Vec<u8>, String);
type CoverImages = Rc<RefCell<HashMap<u32, gtk::Picture>>>;

pub fn open_cover_picker(
    ui: Rc<Ui>,
    game_id: &str,
    initial_kind: GridType,
    parent: &adw::PreferencesDialog,
    cover_row: Option<glib::WeakRef<adw::ActionRow>>,
) {
    let state = ui.state.borrow();
    let Some(game) = state.library.game(game_id).cloned() else {
        return;
    };
    let key = state.settings.sgdb_key();
    let dirs = state.dirs.clone();
    let lang = i18n::resolve(state.settings.language.as_deref());
    drop(state);

    let Some(key) = key else {
        ui.toast(i18n::tr(lang, "set_api_key_first"));
        return;
    };
    let client = Arc::new(SgdbClient::new(key));

    let dialog = adw::Dialog::builder()
        .title(i18n::tr(lang, "choose_a_cover"))
        .content_width(760)
        .content_height(620)
        .build();
    let header = adw::HeaderBar::new();
    let search = gtk::SearchEntry::builder()
        .placeholder_text(i18n::tr(lang, "search_steamgriddb"))
        .text(&game.name)
        .width_request(280)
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

    let flow = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(5)
        .column_spacing(10)
        .row_spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&flow)
        .build();
    let toolbar = adw::ToolbarView::builder().build();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scrolled));
    dialog.set_child(Some(&toolbar));

    let (grid_tx, grid_rx) = std::sync::mpsc::channel::<Vec<Grid>>();
    let (thumb_tx, thumb_rx) = std::sync::mpsc::channel::<ThumbMessage>();
    let grid_rx = Rc::new(RefCell::new(grid_rx));
    let thumb_rx = Rc::new(RefCell::new(thumb_rx));
    let images: CoverImages = Rc::new(RefCell::new(HashMap::new()));

    {
        let search_for_signal = search.clone();
        let kind_group_for_signal = kind_group.clone();
        let client = client.clone();
        let grid_tx = grid_tx.clone();
        let thumb_tx = thumb_tx.clone();
        let load = move || {
            let name = search.text().to_string();
            let kind = if kind_group.active_name().as_deref() == Some("animated") {
                GridType::Animated
            } else {
                GridType::Static
            };
            let client = client.clone();
            let tx = grid_tx.clone();
            let thumbs = thumb_tx.clone();
            std::thread::spawn(move || {
                match client.search(&name).and_then(|games| {
                    let best = games
                        .iter()
                        .find(|item| util::slugify(&item.name) == util::slugify(&name))
                        .or_else(|| games.first())
                        .ok_or(launcherx_core::sgdb::SgdbError::NoApiKey)?;
                    client.grids(best.id, kind)
                }) {
                    Ok(grids) => {
                        for (index, grid) in grids.iter().take(24).enumerate() {
                            if grid.thumb.is_empty() {
                                continue;
                            }
                            if let Ok(bytes) = client.download(&grid.thumb) {
                                let ext = covers::extension_from(&grid.thumb, &grid.mime);
                                let _ = thumbs.send((index as u32, bytes, ext));
                            }
                        }
                        let _ = tx.send(grids);
                    }
                    Err(error) => tracing::warn!("cover search failed: {error}"),
                }
            });
        };
        search_for_signal.connect_search_changed({
            let load = load.clone();
            move |_| load()
        });
        kind_group_for_signal.connect_active_name_notify({
            let load = load.clone();
            move |_| load()
        });
        load();
    }

    let dialog_weak = dialog.downgrade();
    let flow_weak = flow.downgrade();
    let images_weak = images.clone();
    let ui_for_click = ui.clone();
    let game_id_click = game_id.to_string();
    let dirs_click = dirs.clone();
    let client_click = client.clone();
    let thumb_rx_weak = thumb_rx.clone();
    let grid_rx_weak = grid_rx.clone();
    let cover_row_click = cover_row.clone();
    let thumb_dir = dirs.cache_thumbs_dir();
    let thumb_source = glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
        let Some(dialog) = dialog_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let _ = &dialog;
        let mut got_grids = false;
        while let Ok(grids) = grid_rx_weak.borrow_mut().try_recv() {
            got_grids = true;
            if let Some(flow) = flow_weak.upgrade() {
                flow.remove_all();
                images_weak.borrow_mut().clear();
                for (index, grid) in grids.into_iter().take(24).enumerate() {
                    let image = gtk::Picture::builder()
                        .content_fit(gtk::ContentFit::Cover)
                        .width_request(120)
                        .height_request(180)
                        .css_classes(["cover-preview"])
                        .build();
                    images_weak.borrow_mut().insert(index as u32, image.clone());

                    let button = gtk::Button::builder()
                        .css_classes(["card"])
                        .tooltip_text(&grid.mime)
                        .build();
                    button.set_child(Some(&image));
                    let ui = ui_for_click.clone();
                    let id = game_id_click.clone();
                    let dirs = dirs_click.clone();
                    let client = client_click.clone();
                    let grid = grid.clone();
                    let dialog = dialog_weak.upgrade().unwrap();
                    let cover_row = cover_row_click.clone();
                    button.connect_clicked(move |_| {
                        let kind = if grid.mime.contains("webp") || grid.mime.contains("gif") {
                            GridType::Animated
                        } else {
                            GridType::Static
                        };
                        let tx = ui.tx.clone();
                        let id = id.clone();
                        let dirs = dirs.clone();
                        let client = client.clone();
                        let grid = grid.clone();
                        let dialog = dialog.clone();
                        let cover_row = cover_row.clone();
                        let game = game_for_download(&ui, &id);
                        std::thread::spawn(move || {
                            let result = covers::download_grid(&client, &game, &grid, kind, &dirs)
                                .map_err(|error| error.to_string());
                            if let Ok(path) = &result {
                                launcherx_core::cover_sources::record_manual(&dirs, &id, path);
                            }
                            let _ = tx.send(Job::Cover {
                                game_id: id,
                                path: result.as_ref().ok().cloned(),
                                error: result.err(),
                            });
                        });
                        let _ = dialog.close();
                        if let Some(row) = cover_row.and_then(|row| row.upgrade()) {
                            row.set_subtitle(i18n::tr(ui.lang(), "downloading_cover"));
                        }
                    });
                    flow.append(&button);
                }
            }
        }
        while let Ok((index, bytes, ext)) = thumb_rx_weak.borrow_mut().try_recv() {
            if let Some(image) = images_weak.borrow().get(&index) {
                let _ = std::fs::create_dir_all(&thumb_dir);
                let path = thumb_dir.join(format!("thumb-{index}.{ext}"));
                if std::fs::write(&path, &bytes).is_ok() {
                    image.set_file(Some(&gio::File::for_path(&path)));
                }
            }
        }
        if got_grids {
            // Re-render for any thumbnails that arrived before the grid list.
        }
        glib::ControlFlow::Continue
    });
    let _ = thumb_source;

    dialog.present(Some(parent));
}

fn game_for_download(ui: &Rc<Ui>, game_id: &str) -> Game {
    ui.state
        .borrow()
        .library
        .game(game_id)
        .cloned()
        .expect("game disappeared while downloading a cover")
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

pub fn open_settings(ui: Rc<Ui>) {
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
        .description(i18n::tr(lang, "engine_desc"))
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

    let umu_row = entry_row(
        i18n::tr(lang, "umu_run_path"),
        settings
            .umu_run
            .as_ref()
            .map(|path| path.display().to_string())
            .as_deref()
            .unwrap_or(""),
    );
    {
        let ui = ui.clone();
        umu_row.connect_changed(move |row| {
            let text = row.text().to_string();
            ui.state.borrow_mut().settings.umu_run = if text.is_empty() {
                None
            } else {
                Some(PathBuf::from(text))
            };
        });
    }
    engine.add(&umu_row);

    let steam_row = entry_row(
        i18n::tr(lang, "steam_path"),
        settings
            .steam_binary
            .as_ref()
            .map(|path| path.display().to_string())
            .as_deref()
            .unwrap_or(""),
    );
    {
        let ui = ui.clone();
        steam_row.connect_changed(move |row| {
            let text = row.text().to_string();
            ui.state.borrow_mut().settings.steam_binary = if text.is_empty() {
                None
            } else {
                Some(PathBuf::from(text))
            };
        });
    }
    engine.add(&steam_row);

    let env_row = entry_row(
        i18n::tr(lang, "global_env"),
        &settings::env_to_text(&settings.global_env),
    );
    {
        let ui = ui.clone();
        env_row.connect_changed(move |row| {
            // Ignore incomplete input while the user is still typing.
            if let Ok(env) = settings::parse_env_text(&row.text()) {
                ui.state.borrow_mut().settings.global_env = env;
                persist(&ui);
            }
        });
    }
    engine.add(&env_row);
    page.add(&engine);

    let library_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "game_folders"))
        .description(i18n::tr(lang, "game_folders_desc"))
        .build();
    let add_folder = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text(i18n::tr(lang, "add_folder"))
        .build();
    library_group.set_header_suffix(Some(&add_folder));
    let ui_add = ui.clone();
    let library_group_weak = library_group.downgrade();
    add_folder.connect_clicked(move |_| {
        let ui = ui_add.clone();
        let group = library_group_weak.upgrade().unwrap();
        let dialog = gtk::FileDialog::builder()
            .title("Select a folder containing games")
            .modal(true)
            .build();
        dialog.select_folder(
            None::<&gtk::Window>,
            gio::Cancellable::NONE,
            move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    let mut state = ui.state.borrow_mut();
                    if state.settings.add_local_dir(&path) {
                        persist(&ui);
                    }
                    let paths = state.settings.local_library_dirs.clone();
                    drop(state);
                    rebuild_folder_rows(&group, &paths, ui.clone());
                    ui.start_scan(true);
                }
            },
        );
    });
    let folders = settings.local_library_dirs.clone();
    rebuild_folder_rows(&library_group, &folders, ui.clone());
    page.add(&library_group);

    let local_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "local_games"))
        .description(i18n::tr(lang, "local_games_desc"))
        .build();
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
        let row = prefix_row_weak.upgrade().unwrap();
        let ui = ui_pick.clone();
        let dialog = gtk::FileDialog::builder()
            .title("Select the parent folder for local game prefixes")
            .modal(true)
            .build();
        dialog.select_folder(
            None::<&gtk::Window>,
            gio::Cancellable::NONE,
            move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    ui.state.borrow_mut().settings.local_prefix_dir = Some(path.clone());
                    row.set_subtitle(&path.display().to_string());
                    persist(&ui);
                }
            },
        );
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
    local_group.add(&prefix_row);
    page.add(&local_group);

    let sources = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "sources"))
        .build();
    for (title, key) in [
        (i18n::tr(lang, "scan_steam"), 0),
        (i18n::tr(lang, "scan_epic"), 1),
        (i18n::tr(lang, "scan_folders"), 2),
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
        let ui = ui.clone();
        switch.connect_active_notify(move |row| {
            let mut state = ui.state.borrow_mut();
            match key {
                0 => state.settings.scan_steam = row.is_active(),
                1 => state.settings.scan_epic = row.is_active(),
                _ => state.settings.scan_local = row.is_active(),
            }
            drop(state);
            persist(&ui);
        });
        sources.add(&switch);
    }
    let epic_modes = [EpicLaunchMode::Launcher, EpicLaunchMode::Direct];
    let epic_labels: Vec<&str> = epic_modes.iter().map(|mode| mode.label()).collect();
    let epic_combo = combo_row(
        i18n::tr(lang, "epic_games"),
        &epic_labels,
        epic_modes
            .iter()
            .position(|mode| *mode == settings.epic_launch_mode)
            .unwrap_or(0) as u32,
    );
    {
        let ui = ui.clone();
        epic_combo.connect_selected_notify(move |row| {
            ui.state.borrow_mut().settings.epic_launch_mode = epic_modes[row.selected() as usize];
            persist(&ui);
        });
    }
    sources.add(&epic_combo);
    page.add(&sources);

    let fix_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "online_fix"))
        .description(i18n::tr(lang, "online_fix_group_desc"))
        .build();
    let ensure_switch = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "start_steam_for_fix"))
        .subtitle(i18n::tr(lang, "start_steam_for_fix_sub"))
        .active(settings.ensure_steam_for_onlinefix)
        .build();

    {
        let ui = ui.clone();
        ensure_switch.connect_active_notify(move |row| {
            ui.state.borrow_mut().settings.ensure_steam_for_onlinefix = row.is_active();
            persist(&ui);
        });
    }
    fix_group.add(&ensure_switch);
    let overlay_switch = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "steam_overlay"))
        .subtitle(i18n::tr(lang, "steam_overlay_sub"))
        .active(settings.use_steam_overlay)
        .build();
    {
        let ui = ui.clone();
        overlay_switch.connect_active_notify(move |row| {
            ui.state.borrow_mut().settings.use_steam_overlay = row.is_active();
            persist(&ui);
        });
    }
    fix_group.add(&overlay_switch);
    let runtime_switch = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "steam_runtime"))
        .subtitle(i18n::tr(lang, "steam_runtime_sub"))
        .active(settings.use_steam_runtime)
        .build();
    {
        let ui = ui.clone();
        runtime_switch.connect_active_notify(move |row| {
            ui.state.borrow_mut().settings.use_steam_runtime = row.is_active();
            persist(&ui);
        });
    }
    fix_group.add(&runtime_switch);
    page.add(&fix_group);

    let cover_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "covers_group"))
        .description(i18n::tr(lang, "covers_group_desc"))
        .build();
    let animated_switch = adw::SwitchRow::builder()
        .title(i18n::tr(lang, "animated_covers"))
        .subtitle(i18n::tr(lang, "animated_covers_sub"))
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
            ui.rebuild();
        });
    }
    cover_group.add(&animated_switch);

    let key_row = entry_row(i18n::tr(lang, "sgdb_key"), &settings.sgdb_api_key);
    key_row.set_input_purpose(gtk::InputPurpose::Password);
    {
        let ui = ui.clone();
        key_row.connect_changed(move |row| {
            ui.state.borrow_mut().settings.sgdb_api_key = row.text().to_string();
        });
    }
    cover_group.add(&key_row);

    // Cover size slider.
    let size_scale = gtk::Scale::builder()
        .orientation(gtk::Orientation::Horizontal)
        .adjustment(&gtk::Adjustment::new(
            settings.cover_scale.clamp(0.6, 1.6),
            0.6,
            1.6,
            0.1,
            0.2,
            0.0,
        ))
        .draw_value(true)
        .round_digits(1)
        .build();
    {
        let ui = ui.clone();
        size_scale.connect_value_changed(move |scale| {
            ui.state.borrow_mut().settings.cover_scale = scale.value().clamp(0.6, 1.6);
            persist(&ui);
            ui.rebuild_tiles();
        });
    }
    let size_row = adw::ActionRow::builder()
        .title(i18n::tr(lang, "cover_size"))
        .subtitle(i18n::tr(lang, "cover_size_sub"))
        .build();
    size_row.add_suffix(&size_scale);
    cover_group.add(&size_row);
    page.add(&cover_group);

    // Image sources / fallback chain.
    let sources_group = adw::PreferencesGroup::builder()
        .title("Image sources")
        .description("Providers are tried in order when a cover is missing")
        .build();
    let fallback_row = adw::SwitchRow::builder()
        .title("Automatic fallback")
        .subtitle("Try the next provider when one has no cover")
        .active(settings.cover_fallback)
        .build();
    {
        let ui = ui.clone();
        fallback_row.connect_active_notify(move |row| {
            ui.state.borrow_mut().settings.cover_fallback = row.is_active();
            persist(&ui);
        });
    }
    sources_group.add(&fallback_row);

    let retry = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Retry covers without art")
        .valign(gtk::Align::Center)
        .build();
    {
        let ui = ui.clone();
        retry.connect_clicked(move |_| {
            let games: Vec<Game> = ui
                .state
                .borrow()
                .library
                .games()
                .iter()
                .filter(|game| !game.has_valid_cover())
                .cloned()
                .collect();
            ui.start_cover_download(games);
            ui.toast("Retrying covers…");
        });
    }
    sources_group.set_header_suffix(Some(&retry));
    rebuild_provider_rows(&sources_group, &ui);
    page.add(&sources_group);

    // Interface: language selector.
    let interface_group = adw::PreferencesGroup::builder()
        .title(i18n::tr(lang, "language"))
        .description(i18n::tr(lang, "language_sub"))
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
    let ui_close = ui.clone();
    dialog.connect_closed(move |_| persist(&ui_close));
    let (proton_count, library_count) = {
        let state = ui.state.borrow();
        (state.proton.len(), state.library.games().len())
    };
    tracing::debug!(
        "settings opened with {proton_count} Proton installs and {library_count} games in {}",
        dirs.config_dir.display()
    );
    dialog.present(Some(&ui.window));
}

fn rebuild_folder_rows(group: &adw::PreferencesGroup, paths: &[PathBuf], ui: Rc<Ui>) {
    // The group also owns its header suffix (the add button). Removing
    // `first_child()` in a loop would try to remove that suffix forever and
    // freeze the dialog, so collect only the rows we added ourselves.
    let mut rows = Vec::new();
    let mut child = group.first_child();
    while let Some(widget) = child {
        if let Ok(row) = widget.clone().downcast::<adw::ActionRow>() {
            rows.push(row);
        }
        child = widget.next_sibling();
    }
    for row in rows {
        group.remove(&row);
    }
    for path in paths {
        let row = action_row("", &path.display().to_string());
        let lang = i18n::resolve(ui.state.borrow().settings.language.as_deref());
        row.set_title(
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(i18n::tr(lang, "games_folder")),
        );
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
            ui.rebuild();
        });
        group.add(&row);
    }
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

fn provider_entry(
    expander: &adw::ExpanderRow,
    title: &str,
    value: &str,
    kind: ProviderKind,
    field: ProviderField,
    ui: &Rc<Ui>,
) {
    let row = adw::EntryRow::builder().title(title).text(value).build();
    if matches!(
        field,
        ProviderField::ApiKey | ProviderField::ClientSecret | ProviderField::Password
    ) {
        row.set_input_purpose(gtk::InputPurpose::Password);
    }
    let ui = ui.clone();
    row.connect_changed(move |entry| {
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
    });
    expander.add_row(&row);
}

fn rebuild_provider_rows(group: &adw::PreferencesGroup, ui: &Rc<Ui>) {
    let mut old = Vec::new();
    let mut child = group.first_child();
    while let Some(widget) = child {
        old.push(widget.clone());
        child = widget.next_sibling();
    }
    for widget in old {
        if let Ok(row) = widget.downcast::<adw::ExpanderRow>() {
            group.remove(&row);
        }
    }

    let configs: Vec<ProviderConfig> = ui.state.borrow().settings.providers.clone();
    for (index, cfg) in configs.iter().enumerate() {
        let expander = adw::ExpanderRow::builder()
            .title(cfg.kind.label())
            .subtitle(if cfg.enabled { "Enabled" } else { "Disabled" })
            .build();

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
                        "Enabled"
                    } else {
                        "Disabled"
                    });
                }
                persist(&ui);
            });
        }
        expander.add_suffix(&switch);

        for (icon, tooltip, direction) in [
            ("go-up-symbolic", "Move up", -1),
            ("go-down-symbolic", "Move down", 1),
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
                if let Some(group) = group.upgrade() {
                    rebuild_provider_rows(&group, &ui);
                }
            });
            expander.add_suffix(&button);
        }

        let test = gtk::Button::builder()
            .label("Test")
            .valign(gtk::Align::Center)
            .build();
        {
            let ui = ui.clone();
            let config = cfg.clone();
            test.connect_clicked(move |_| {
                let tx = ui.tx.clone();
                let config = config.clone();
                std::thread::spawn(move || {
                    let result = launcherx_core::providers::test_connection(&config);
                    let message = match result {
                        Ok(()) => format!("{}: OK", config.kind.label()),
                        Err(error) => format!("{}: {error}", config.kind.label()),
                    };
                    let _ = tx.send(Job::Message(message));
                });
            });
        }
        expander.add_suffix(&test);

        match cfg.kind {
            ProviderKind::LaunchBox => {}
            ProviderKind::Igdb => {
                provider_entry(
                    &expander,
                    "Client ID",
                    &cfg.client_id,
                    cfg.kind,
                    ProviderField::ClientId,
                    ui,
                );
                provider_entry(
                    &expander,
                    "Client secret",
                    &cfg.client_secret,
                    cfg.kind,
                    ProviderField::ClientSecret,
                    ui,
                );
            }
            ProviderKind::ScreenScraper => {
                provider_entry(
                    &expander,
                    "Username",
                    &cfg.username,
                    cfg.kind,
                    ProviderField::Username,
                    ui,
                );
                provider_entry(
                    &expander,
                    "Password",
                    &cfg.password,
                    cfg.kind,
                    ProviderField::Password,
                    ui,
                );
            }
            _ => provider_entry(
                &expander,
                "API key",
                &cfg.api_key,
                cfg.kind,
                ProviderField::ApiKey,
                ui,
            ),
        }

        group.add(&expander);
    }
}

fn sync_covers(dirs: &AppDirs, library: &mut launcherx_core::library::Library, kind: CoverType) {
    let grid_type = match kind {
        CoverType::Static => GridType::Static,
        CoverType::Animated => GridType::Animated,
    };
    for game in library.games_mut() {
        let slug = util::slugify(&game.id);
        let prefix = format!("{slug}-");
        let wanted = format!(
            "{prefix}{}.",
            match grid_type {
                GridType::Static => "static",
                GridType::Animated => "animated",
            }
        );
        let Ok(entries) = std::fs::read_dir(dirs.covers_dir()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&wanted) {
                game.cover = Some(entry.path());
                break;
            }
        }
    }
}
