// libadwaita 1.6 deprecates `MessageDialog` and `PreferencesWindow` in favour of
// the newer dialog APIs; the replacements are not available on every supported
// libadwaita version yet.
#![allow(deprecated)]

mod details;
mod list;
mod multi;
mod preferences;
mod util;
mod welcome;
mod window;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;

use crate::paths;

pub fn run(args: Vec<String>, version: &str) -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(paths::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    let version = version.to_string();
    let version_for_about = version.clone();

    app.connect_startup(|_| {
        util::setup_icon_theme();
        util::load_css();
        setup_logging();
    });

    app.add_action(&action("about", {
        let version = version_for_about.clone();
        move |app| {
            let about = adw::AboutDialog::builder()
                .application_name("Gear Lever")
                .application_icon(paths::APP_ID)
                .version(&version)
                .developers(["Lorenzo Paderi"])
                .copyright("2024 Lorenzo Paderi")
                .issue_url("https://github.com/mijorus/gearlever")
                .build();

            if let Some(window) = app.active_window() {
                about.present(Some(&window));
            } else {
                about.present(None::<&gtk::Window>);
            }
        }
    }));

    app.add_action(&action("preferences", |app| {
        let parent = app.active_window();
        preferences::present(parent.as_ref());
    }));

    app.add_action(&action("open-log-file", |_app| {
        let folder = paths::state_dir().join(paths::APP_NAME);
        let _ = std::fs::create_dir_all(&folder);
        util::open_folder(&folder);
    }));

    app.add_action(&action("open-welcome-screen", |app| {
        if let Some(window) = app.active_window() {
            welcome::present(Some(&window));
        }
    }));

    app.set_accels_for_action("app.preferences", &["<primary>comma"]);
    app.set_accels_for_action("app.open-welcome-screen", &["F1"]);

    let state: Rc<RefCell<Option<Rc<window::MainWindow>>>> = Rc::new(RefCell::new(None));

    let state_for_open_action = state.clone();
    app.add_action(&action("open", move |_app| {
        if let Some(window) = active_window(&state_for_open_action) {
            window.open_file_chooser();
        }
    }));
    app.set_accels_for_action("app.open", &["<primary>o"]);

    let state_for_activate = state.clone();
    app.connect_activate(move |app| {
        if let Some(window) = active_window(&state_for_activate) {
            window.present();
            return;
        }

        let window = window::MainWindow::new(app);
        window.present();
        *state_for_activate.borrow_mut() = Some(window);
    });

    let state_for_open = state.clone();
    app.connect_open(move |app, files, _| {
        let paths: Vec<PathBuf> = files.iter().filter_map(|file| file.path()).collect();

        let window = if let Some(window) = active_window(&state_for_open) {
            window
        } else {
            let window = window::MainWindow::new(app);
            *state_for_open.borrow_mut() = Some(window.clone());
            window
        };

        window.set_from_file(paths);
        window.present();
    });

    app.run_with_args(&args)
}

fn active_window(
    state: &Rc<RefCell<Option<Rc<window::MainWindow>>>>,
) -> Option<Rc<window::MainWindow>> {
    state
        .borrow()
        .as_ref()
        .filter(|window| window.window.is_visible())
        .cloned()
}

fn action<F>(name: &str, callback: F) -> gio::SimpleAction
where
    F: Fn(&adw::Application) + 'static,
{
    let action = gio::SimpleAction::new(name, None);
    action.connect_activate(move |_, _| {
        if let Some(app) = gio::Application::default().and_downcast::<adw::Application>() {
            callback(&app);
        }
    });
    action
}

fn setup_logging() {
    let folder = paths::state_dir().join(paths::APP_NAME);
    let _ = std::fs::create_dir_all(&folder);
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(format!("{}.log", paths::APP_NAME)));

    let _ = std::fs::create_dir_all(paths::tmp_dir());
}
