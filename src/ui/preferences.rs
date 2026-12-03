use std::path::Path;

use adw::prelude::*;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;

use crate::settings;

pub fn present(parent: Option<&gtk::Window>) {
    let window = adw::PreferencesWindow::builder()
        .title("Preferences")
        .default_width(700)
        .default_height(700)
        .modal(false)
        .build();

    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
    }

    let page = adw::PreferencesPage::new();

    let general = adw::PreferencesGroup::builder().title("General").build();

    let location_row = adw::ActionRow::builder()
        .title("AppImage default location")
        .subtitle(settings::string("appimages-default-folder", "~/AppImages"))
        .build();

    let pick_btn = gtk::Button::builder()
        .icon_name("gearlever-file-manager-symbolic")
        .valign(gtk::Align::Center)
        .build();
    location_row.add_suffix(&pick_btn);
    general.add(&location_row);

    general.add(&switch_row(
        "Show integrated AppImages outside the default folder",
        "manage-files-outside-default-folder",
        Some("List AppImages that have been integrated into the system menu but are located outside the default folder"),
    ));

    general.add(&switch_row(
        "Preview new apps in a minimal UI",
        "preview-minimal-ui",
        None,
    ));

    general.add(&switch_row(
        "Use safe mechanisms to load metadata",
        "block-unsafe-extractor",
        Some("If enabled, the app will try to load an AppImage without using the built-in appimage-extract command.\nDisable only if you trust your sources: malicious apps could execute code when loading the metadata."),
    ));

    let updates = adw::PreferencesGroup::builder()
        .title("Updates management")
        .build();
    let background = switch_row(
        "Check updates on system startup",
        "fetch-updates-in-background",
        Some("Receive a notification when a new update is detected; updates will not be installed automatically"),
    );
    updates.add(&background);

    let file_management = adw::PreferencesGroup::builder()
        .title("File management")
        .build();

    let move_row = adw::ActionRow::builder()
        .title("Move AppImages into the destination folder")
        .subtitle("Reduce disk usage")
        .build();
    let move_check = gtk::CheckButton::builder()
        .valign(gtk::Align::Center)
        .active(settings::boolean("move-appimage-on-integration", true))
        .build();
    move_row.add_prefix(&move_check);

    let copy_row = adw::ActionRow::builder()
        .title("Clone AppImages into the destination folder")
        .subtitle("Keep the original file and create a copy in the destination folder")
        .build();
    let copy_check = gtk::CheckButton::builder()
        .valign(gtk::Align::Center)
        .active(!settings::boolean("move-appimage-on-integration", true))
        .build();
    copy_check.set_group(Some(&move_check));
    copy_row.add_prefix(&copy_check);

    file_management.add(&move_row);
    file_management.add(&copy_row);

    let naming = adw::PreferencesGroup::builder()
        .title("Naming conventions")
        .build();
    naming.add(&switch_row(
        "Use executable name for integrated terminal apps",
        "exec-as-name-for-terminal-apps",
        Some("If enabled, apps that run in the terminal are renamed as their executable.\nYou would need to add the aforementioned folder to your $PATH manually.\n\nFor example, \"golang_x86_64.appimage\" will be saved as \"go\""),
    ));

    let debugging = adw::PreferencesGroup::builder().title("Debugging").build();
    debugging.add(&switch_row(
        "Enable debug logs",
        "debug-logs",
        Some("Increases log verbosity, occupying more disk space and potentially impacting performance.\nRequires a restart."),
    ));

    page.add(&general);
    page.add(&updates);
    page.add(&file_management);
    page.add(&naming);
    page.add(&debugging);
    window.add(&page);

    let window_for_pick = window.clone();
    let location_for_pick = location_row.clone();
    pick_btn.connect_clicked(move |_| {
        select_folder(&window_for_pick, location_for_pick.clone());
    });

    move_check.connect_toggled(move |button| {
        if button.is_active() {
            settings::set_boolean("move-appimage-on-integration", true);
        }
    });

    copy_check.connect_toggled(move |button| {
        if button.is_active() {
            settings::set_boolean("move-appimage-on-integration", false);
        }
    });

    background.connect_active_notify(move |row| {
        let value = row.is_active();
        settings::set_boolean("fetch-updates-in-background", value);
        request_background(value);
    });

    window.present();
}

fn switch_row(title: &str, key: &'static str, subtitle: Option<&str>) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .subtitle(subtitle.unwrap_or(""))
        .active(settings::boolean(key, false))
        .build();

    row.connect_active_notify(move |row| {
        settings::set_boolean(key, row.is_active());
    });

    row
}

fn select_folder(window: &adw::PreferencesWindow, row: adw::ActionRow) {
    let dialog = gtk::FileDialog::builder()
        .title("Select a folder")
        .modal(true)
        .build();

    let window = window.clone();
    let window_for_error = window.clone();
    dialog.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
        let Ok(file) = result else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };

        if is_writable(&path) {
            let value = path.to_string_lossy().to_string();
            settings::set_string("appimages-default-folder", &value);
            row.set_subtitle(&value);
        } else {
            let dialog = adw::MessageDialog::builder()
                .transient_for(&window_for_error)
                .heading("Error")
                .body("The folder must be writable")
                .build();
            dialog.add_response("close", "Dismiss");
            dialog.present();
        }
    });
}

fn is_writable(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }

    let probe = path.join(format!(".gearlever-write-test-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn request_background(enabled: bool) {
    let executable = std::env::var("APPIMAGE").unwrap_or_else(|_| "gearlever".to_string());
    let executable = executable.replace('\'', "\\'");

    let text = format!(
        "('', {{'reason': <'Gear Lever background updates fetch'>, 'autostart': <{enabled}>, 'background': <true>, 'commandline': <['{executable}', '--fetch-updates']>}})"
    );

    let Some(variant_type) = glib::VariantTy::new("(sa{sv})").ok() else {
        return;
    };
    let Ok(arguments) = glib::Variant::parse(Some(variant_type), &text) else {
        return;
    };

    let proxy = gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        gio::DBusProxyFlags::NONE,
        None,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Background",
        None::<&gio::Cancellable>,
    );

    if let Ok(proxy) = proxy {
        let _ = proxy.call_sync(
            "RequestBackground",
            Some(&arguments),
            gio::DBusCallFlags::NONE,
            -1,
            None::<&gio::Cancellable>,
        );
    }
}
