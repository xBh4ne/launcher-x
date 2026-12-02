// SPDX-License-Identifier: GPL-3.0-or-later

//! First-run setup guide.
//!
//! The AppImage cannot install system packages, so a new user needs a short
//! explanation of what the launcher expects, with the exact command for their
//! distribution and a copy button. Shown once unless the user asks for it
//! again.

use std::fs;
use std::rc::Rc;

use adw::prelude::*;

use launcherx_core::i18n;

use crate::app::Ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Arch,
    Debian,
    Fedora,
    Unknown,
}

struct Distro {
    family: Family,
}

fn detect() -> Distro {
    let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let mut id = String::new();
    let mut like = String::new();
    for line in text.lines() {
        let value = |prefix: &str| {
            line.strip_prefix(prefix)
                .map(|v| v.trim_matches('"').to_lowercase())
        };
        if let Some(value) = value("ID=") {
            id = value;
        } else if let Some(value) = value("ID_LIKE=") {
            like = value;
        }
    }
    let haystack = format!("{id} {like}");
    let family = if haystack.contains("arch") || haystack.contains("manjaro") {
        Family::Arch
    } else if haystack.contains("debian")
        || haystack.contains("ubuntu")
        || haystack.contains("mint")
    {
        Family::Debian
    } else if haystack.contains("fedora") || haystack.contains("rhel") {
        Family::Fedora
    } else {
        Family::Unknown
    };
    Distro { family }
}

fn command(family: Family) -> &'static str {
    match family {
        Family::Arch => {
            "sudo pacman -S --needed gtk4 libadwaita umu-launcher cabextract curl xdg-utils"
        }
        Family::Debian => {
            "sudo apt install libgtk-4-1 libadwaita-1-0 cabextract curl xdg-utils libfuse2"
        }
        Family::Fedora => {
            "sudo dnf install gtk4 libadwaita umu-launcher cabextract curl xdg-utils fuse"
        }
        Family::Unknown => "",
    }
}

fn family_label(family: Family) -> &'static str {
    match family {
        Family::Arch => "Arch / CachyOS",
        Family::Debian => "Debian / Ubuntu",
        Family::Fedora => "Fedora",
        Family::Unknown => "",
    }
}

pub(crate) fn show(ui: Rc<Ui>) {
    let lang = ui.lang();
    // The guide can stay open while the user installs packages: do not keep
    // decoding animated covers behind it.
    ui.pause_animations();
    let distro = detect();
    let window = adw::Window::builder()
        .transient_for(&ui.window)
        .modal(true)
        .default_width(620)
        .build();
    window.set_title(Some(i18n::tr(lang, "setup_title")));

    let header = adw::HeaderBar::new();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(8)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();

    let title = gtk::Label::builder()
        .label(i18n::tr(lang, "setup_title"))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    let intro = gtk::Label::builder()
        .label(i18n::tr(lang, "setup_intro"))
        .xalign(0.0)
        .wrap(true)
        .build();
    content.append(&title);
    content.append(&intro);

    // Requirements, one short line each.
    let needs = gtk::Label::builder()
        .label(format!(
            "• {}\n• {}\n• {}\n• {}",
            i18n::tr(lang, "setup_need_gui"),
            i18n::tr(lang, "setup_need_umu"),
            i18n::tr(lang, "setup_need_tools"),
            i18n::tr(lang, "setup_need_steam"),
        ))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    content.append(&needs);

    let families: Vec<Family> = match distro.family {
        Family::Unknown => vec![Family::Arch, Family::Debian, Family::Fedora],
        family => vec![family],
    };
    for family in families {
        let label = gtk::Label::builder()
            .label(family_label(family))
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        content.append(&label);
        let command = command(family);
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["setup-command"])
            .build();
        let text = gtk::Label::builder()
            .label(command)
            .xalign(0.0)
            .selectable(true)
            .hexpand(true)
            .wrap(true)
            .css_classes(["monospace"])
            .build();
        let copy = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(i18n::tr(lang, "setup_copy"))
            .valign(gtk::Align::Center)
            .build();
        let window_copy = window.clone();
        let command_copy = command.to_string();
        let ui_copy = ui.clone();
        copy.connect_clicked(move |_| {
            window_copy.clipboard().set_text(&command_copy);
            ui_copy.toast(i18n::tr(lang, "setup_copied"));
        });
        row.append(&text);
        row.append(&copy);
        content.append(&row);
    }

    if distro.family == Family::Debian {
        let note = gtk::Label::builder()
            .label(i18n::tr(lang, "setup_umu_note"))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build();
        content.append(&note);
    }

    let done = gtk::Button::builder()
        .label(i18n::tr(lang, "done"))
        .halign(gtk::Align::End)
        .css_classes(["suggested-action", "pill"])
        .build();
    {
        let window = window.clone();
        done.connect_clicked(move |_| {
            window.close();
        });
    }
    content.append(&done);

    let toolbar = adw::ToolbarView::builder().build();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    window.set_content(Some(&toolbar));

    // "Do not show again" lives in the header so the content stays short.
    let hide = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .tooltip_text(i18n::tr(lang, "setup_dont_show"))
        .build();
    let hide_label = gtk::Label::builder()
        .label(i18n::tr(lang, "setup_dont_show"))
        .css_classes(["caption"])
        .build();
    let hide_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_end(8)
        .build();
    hide_box.append(&hide_label);
    hide_box.append(&hide);
    header.pack_end(&hide_box);
    {
        let ui = ui.clone();
        let window = window.clone();
        let hide = hide.clone();
        window.connect_close_request(move |_| {
            ui.state.borrow_mut().settings.hide_setup_guide = hide.is_active();
            ui.schedule_save_settings();
            ui.resume_animations();
            glib::Propagation::Proceed
        });
    }

    crate::cursors::apply_on_map(&window);
    window.present();
}
