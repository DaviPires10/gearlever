use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::prelude::*;
use gtk::{glib, pango};
use libadwaita as adw;

use crate::appimage::{self, AppElement, UpdateLogic};
use crate::config::{self, Config};
use crate::hash;
use crate::http;
use crate::managers::{self, FormKind, Manager};
use crate::shell;

use super::util;

#[derive(Debug)]
pub enum DetailEvent {
    Uninstalled,
    Changed,
    UpdateStarted,
    UpdateEnded,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    NotInstalled,
    Installed,
    Installing,
    Uninstalling,
    PreparingUpdate,
    Updating,
}

struct FormRow {
    key: &'static str,
    value: FormValue,
}

enum FormValue {
    Entry(adw::EntryRow),
    Switch(adw::SwitchRow),
}

impl FormRow {
    fn text(&self) -> String {
        match &self.value {
            FormValue::Entry(entry) => entry.text().to_string(),
            FormValue::Switch(row) => {
                if row.is_active() {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
        }
    }
}

struct State {
    element: Option<AppElement>,
    status: Status,
    manager: Option<Manager>,
    minimal: bool,
    conflict_resolved: bool,
    load_id: u64,
    command_generation: u64,
    env_rows: Vec<(gtk::Entry, gtk::Entry)>,
}

struct LoadedInfo {
    element: AppElement,
    icon: util::IconSpec,
    architecture: Option<String>,
    appimage_type: Option<String>,
    hashes: Option<(String, String, String)>,
    terminal: bool,
}

pub struct Details {
    pub root: gtk::ScrolledWindow,
    state: RefCell<State>,
    details_row: gtk::Box,
    icon_slot: RefCell<gtk::Widget>,
    title: gtk::Label,
    subtitle: gtk::Label,
    pills: adw::ToggleGroup,
    primary_btn: gtk::Button,
    secondary_btn: gtk::Button,
    update_btn: gtk::Button,
    actions_row: gtk::Box,
    spinner_row: gtk::Box,
    spinner: gtk::Spinner,
    third_row: gtk::Box,
    extra: RefCell<gtk::Box>,
    banner: adw::Banner,
    form_group: RefCell<Option<adw::PreferencesGroup>>,
    form_rows: RefCell<Vec<FormRow>>,
    source_row: RefCell<Option<adw::ComboRow>>,
    save_button: RefCell<Option<gtk::Button>>,
    env_container: RefCell<Option<gtk::Box>>,
    env_save_button: RefCell<Option<gtk::Button>>,
    hash_row: RefCell<Option<adw::ActionRow>>,
    handler: RefCell<Option<Box<dyn Fn(DetailEvent)>>>,
    ui: RefCell<Option<util::UiChannel<Self>>>,
}

impl Details {
    pub fn new() -> Rc<Self> {
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .build();

        let main_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(20)
            .margin_end(20)
            .build();

        let details_row = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let icon_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);

        let title = gtk::Label::builder()
            .label("")
            .css_classes(["title-1"])
            .hexpand(true)
            .halign(gtk::Align::Center)
            .wrap(true)
            .build();

        let subtitle = gtk::Label::builder()
            .label("")
            .halign(gtk::Align::Center)
            .css_classes(["dim-label", "subtitle"])
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(50)
            .lines(2)
            .justify(gtk::Justification::Center)
            .selectable(true)
            .build();

        let title_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .spacing(2)
            .margin_top(5)
            .build();
        title_col.append(&title);
        title_col.append(&subtitle);

        let pills = adw::ToggleGroup::builder()
            .can_target(false)
            .halign(gtk::Align::Center)
            .margin_top(20)
            .margin_bottom(10)
            .css_classes(["round"])
            .build();

        let primary_btn = gtk::Button::builder()
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .width_request(200)
            .css_classes(["big-btn", "text-button"])
            .build();

        let secondary_btn = gtk::Button::builder()
            .valign(gtk::Align::Center)
            .width_request(200)
            .css_classes(["big-btn", "text-button"])
            .build();

        let update_btn = gtk::Button::builder()
            .label("Update")
            .valign(gtk::Align::Center)
            .width_request(200)
            .visible(false)
            .css_classes(["big-btn", "text-button", "suggested-action"])
            .build();

        let buttons_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .spacing(10)
            .build();
        buttons_row.append(&secondary_btn);
        buttons_row.append(&primary_btn);

        let actions_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .spacing(10)
            .margin_top(20)
            .build();
        actions_row.append(&buttons_row);
        actions_row.append(&update_btn);

        details_row.append(&icon_slot);
        details_row.append(&title_col);
        details_row.append(&pills);
        details_row.append(&actions_row);

        let spinner_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .margin_top(20)
            .margin_bottom(20)
            .build();
        let spinner = gtk::Spinner::builder().spinning(true).visible(true).build();
        spinner_row.append(&spinner);

        let third_row = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let extra = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(20)
            .build();
        third_row.append(&extra);

        main_box.append(&details_row);
        main_box.append(&spinner_row);
        main_box.append(&third_row);

        let clamp = adw::Clamp::builder()
            .child(&main_box)
            .maximum_size(600)
            .margin_top(10)
            .margin_bottom(20)
            .build();

        let banner = adw::Banner::builder().use_markup(true).build();
        banner.set_revealed(false);

        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.append(&banner);
        container.append(&clamp);
        root.set_child(Some(&container));

        let page = Rc::new(Self {
            root,
            state: RefCell::new(State {
                element: None,
                status: Status::NotInstalled,
                manager: None,
                minimal: false,
                conflict_resolved: false,
                load_id: 0,
                command_generation: 0,
                env_rows: Vec::new(),
            }),
            details_row,
            icon_slot: RefCell::new(icon_slot.upcast()),
            title,
            subtitle,
            pills,
            primary_btn,
            secondary_btn,
            update_btn,
            actions_row,
            spinner_row,
            spinner,
            third_row,
            extra: RefCell::new(extra),
            banner,
            form_group: RefCell::new(None),
            form_rows: RefCell::new(Vec::new()),
            source_row: RefCell::new(None),
            save_button: RefCell::new(None),
            env_container: RefCell::new(None),
            env_save_button: RefCell::new(None),
            hash_row: RefCell::new(None),
            handler: RefCell::new(None),
            ui: RefCell::new(None),
        });

        page.connect_events();
        page
    }

    pub fn set_handler(&self, handler: impl Fn(DetailEvent) + 'static) {
        *self.handler.borrow_mut() = Some(Box::new(handler));
    }

    fn emit(&self, event: DetailEvent) {
        if let Some(handler) = self.handler.borrow().as_ref() {
            handler(event);
        }
    }

    fn ui(&self) -> util::UiChannel<Self> {
        self.ui
            .borrow()
            .as_ref()
            .expect("ui channel initialized")
            .clone()
    }

    fn connect_events(self: &Rc<Self>) {
        *self.ui.borrow_mut() = Some(util::UiChannel::new(Rc::downgrade(self)));

        let weak = Rc::downgrade(self);
        self.primary_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.primary_clicked();
            }
        });

        let weak = Rc::downgrade(self);
        self.secondary_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.secondary_clicked();
            }
        });

        let weak = Rc::downgrade(self);
        self.update_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.update_clicked();
            }
        });

        let weak = Rc::downgrade(self);
        self.banner.connect_button_clicked(move |banner| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            let Some(mut element) = page.element() else {
                return;
            };

            let path = std::path::Path::new(&element.file_path);
            if let Err(error) = appimage::set_trusted(path) {
                page.show_error(&error.to_string());
                return;
            }

            element.trusted = true;
            page.state.borrow_mut().element = Some(element.clone());
            banner.set_revealed(false);
            page.set_element(element);
        });
    }

    pub fn element(&self) -> Option<AppElement> {
        self.state.borrow().element.clone()
    }

    pub fn set_minimal_ui(&self, enabled: bool) {
        self.state.borrow_mut().minimal = enabled;
        self.third_row.set_visible(!enabled);
        self.pills.set_visible(!enabled);

        if enabled {
            self.actions_row.set_orientation(gtk::Orientation::Vertical);
            self.root
                .set_policy(gtk::PolicyType::Never, gtk::PolicyType::Never);
        } else {
            self.actions_row.set_orientation(gtk::Orientation::Vertical);
            self.root
                .set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        }

        if let Some(buttons) = self.actions_row.first_child().and_downcast::<gtk::Box>() {
            buttons.set_orientation(if enabled {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
        }
    }

    pub fn set_element(self: &Rc<Self>, mut element: AppElement) {
        let load_id = {
            let mut state = self.state.borrow_mut();
            state.element = Some(element.clone());
            state.status = if element.installed {
                Status::Installed
            } else {
                Status::NotInstalled
            };
            state.manager = None;
            state.conflict_resolved = false;
            state.env_rows.clear();
            state.load_id += 1;
            state.load_id
        };

        *self.form_group.borrow_mut() = None;
        *self.source_row.borrow_mut() = None;
        *self.save_button.borrow_mut() = None;
        *self.env_container.borrow_mut() = None;
        *self.env_save_button.borrow_mut() = None;
        *self.hash_row.borrow_mut() = None;
        self.form_rows.borrow_mut().clear();

        self.before_load();

        let theme_available = util::theme_icon_available(&element);
        let ui = self.ui();

        std::thread::spawn(move || {
            let path = std::path::PathBuf::from(&element.file_path);
            let mut extracted_icon = None;

            if !element.installed && element.trusted {
                if let Ok(extracted) = appimage::load_metadata(&path) {
                    appimage::apply_extracted_data(&mut element, &extracted);
                    if let Some(icon) = extracted.icon_file {
                        if icon.is_file() {
                            extracted_icon = Some(icon);
                        }
                    }
                }
            }

            let architecture = element
                .architecture
                .clone()
                .or_else(|| appimage::get_elf_architecture(&path));
            let appimage_type = appimage::get_appimage_type(&path).ok();
            let terminal = element
                .desktop
                .as_ref()
                .map(|desktop| desktop.terminal())
                .unwrap_or(false);

            let icon = if !element.trusted {
                util::IconSpec::Missing
            } else if element.installed {
                util::icon_for_element_with_theme(&element, theme_available)
            } else if let Some(icon) = extracted_icon {
                util::IconSpec::File(icon)
            } else if let Some(desktop) = &element.desktop {
                let desktop_icon = desktop.icon();
                if desktop_icon.contains('/') && Path::new(&desktop_icon).is_file() {
                    util::IconSpec::File(std::path::PathBuf::from(desktop_icon))
                } else if !desktop_icon.is_empty()
                    && desktop_icon != "applications-other"
                    && !desktop_icon.contains('/')
                {
                    util::IconSpec::Name(desktop_icon)
                } else {
                    util::IconSpec::Missing
                }
            } else {
                util::IconSpec::Missing
            };

            let info = LoadedInfo {
                element,
                icon,
                architecture,
                appimage_type,
                hashes: None,
                terminal,
            };
            let installed = info.element.installed;

            ui.send(move |page| {
                if page.state.borrow().load_id != load_id {
                    return;
                }

                page.complete_load(info);
            });

            if !installed {
                if let Ok((md5, sha1, sha256)) = hash::hash_file_all(&path) {
                    ui.send(move |page| {
                        if page.state.borrow().load_id != load_id {
                            return;
                        }
                        if let Some(row) = page.hash_row.borrow().as_ref() {
                            row.set_subtitle(&format!(
                                "md5: {md5}\nsha1: {sha1}\nsha256: {sha256}"
                            ));
                        }
                    });
                }
            }
        });
    }

    fn before_load(&self) {
        self.show_spinner(true);
        self.title.set_visible(false);
        self.subtitle.set_visible(false);
        self.primary_btn.set_visible(false);
        self.secondary_btn.set_visible(false);
        self.update_btn.set_visible(false);
        self.banner.set_revealed(false);
        self.pills.set_visible(false);

        self.details_row.remove(&self.icon_slot.borrow().clone());
        util::remove_children(&*self.extra.borrow());
    }

    fn complete_load(self: &Rc<Self>, info: LoadedInfo) {
        {
            let mut state = self.state.borrow_mut();
            state.element = Some(info.element.clone());
            state.status = if info.element.installed {
                Status::Installed
            } else {
                Status::NotInstalled
            };
        }

        let image = util::image_from_spec(&info.icon);
        image.set_pixel_size(128);
        self.details_row.prepend(&image);
        *self.icon_slot.borrow_mut() = image.clone().upcast::<gtk::Widget>();

        self.title.set_label(&info.element.name);
        self.subtitle.set_text(&info.element.description);
        self.subtitle
            .set_visible(!info.element.description.trim().is_empty());

        self.pills.remove_all();

        if let Some(version) = &info.element.version {
            let toggle = adw::Toggle::new();
            toggle.set_label(Some(version));
            self.pills.add(toggle);
        }

        let size = adw::Toggle::new();
        size.set_label(Some(&util::format_size(info.element.size)));
        self.pills.add(size);

        if let Some(appimage_type) = &info.appimage_type {
            let kind = adw::Toggle::new();
            kind.set_label(Some(&format!("AppImage Type. {appimage_type}")));
            self.pills.add(kind);
        }

        self.pills.set_active(0);
        self.pills.set_visible(!self.state.borrow().minimal);

        self.primary_btn.set_visible(true);
        self.secondary_btn.set_visible(true);
        self.title.set_visible(true);

        let info_list = gtk::ListBox::new();
        info_list.add_css_class("boxed-list");
        info_list.append(&self.path_row(&info.element));

        if let Some((md5, sha1, sha256)) = &info.hashes {
            let row = adw::ActionRow::builder()
                .title("Hash")
                .subtitle(format!("md5: {md5}\nsha1: {sha1}\nsha256: {sha256}"))
                .selectable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("gl-hash-symbolic"));
            info_list.append(&row);
            *self.hash_row.borrow_mut() = Some(row);
        } else if !info.element.installed {
            let row = adw::ActionRow::builder()
                .title("Hash")
                .subtitle("Calculating...")
                .selectable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("gl-hash-symbolic"));
            info_list.append(&row);
            *self.hash_row.borrow_mut() = Some(row);
        }

        if info.element.installed {
            info_list.append(&self.command_args_row(&info.element));
            info_list.append(&self.website_row(&info.element));
        }

        let reload_list = gtk::ListBox::new();
        reload_list.add_css_class("boxed-list");

        if info.element.installed {
            reload_list.append(&self.reload_row());
            self.extra.borrow().append(&reload_list);
        }

        self.extra.borrow().append(&info_list);

        if info.element.installed {
            let group = self.build_update_group(&info.element);
            self.extra.borrow().append(&group);

            let env_group = self.build_env_group(&info.element);
            self.extra.borrow().append(&env_group);
        }

        self.update_status(info.terminal);

        let system_arch = std::env::consts::ARCH;
        let incompatible = info
            .architecture
            .as_deref()
            .map(|arch| arch != system_arch)
            .unwrap_or(false);

        if incompatible {
            self.banner
                .set_title("This app might not be compatible with your system architecture");
            self.banner.set_button_label(None);
            self.banner.set_revealed(true);
        } else if info.element.installed && info.element.external_folder {
            self.banner.set_title(
                "This app is located outside the default folder\n<small>You can hide external apps in the settings</small>",
            );
            self.banner.set_button_label(None);
            self.banner.set_revealed(true);
        } else if !info.element.installed && !info.element.trusted {
            self.banner
                .set_title("Please, verify the source of this app before opening it");
            self.banner.set_button_label(Some("Unlock"));
            self.banner.set_revealed(true);
            self.primary_btn.set_sensitive(false);
            self.secondary_btn.set_sensitive(false);
        } else {
            self.banner.set_revealed(false);
        }

        self.show_spinner(false);
    }

    fn show_spinner(&self, visible: bool) {
        // Keep the row visible so its margins preserve the gap between the
        // action buttons and the metadata list, as in the original UI.
        self.spinner_row.set_visible(true);
        self.spinner.set_visible(visible);
        self.spinner.set_spinning(visible);
    }

    fn is_terminal(&self) -> bool {
        self.state
            .borrow()
            .element
            .as_ref()
            .and_then(|element| element.desktop.as_ref())
            .map(|desktop| desktop.terminal())
            .unwrap_or(false)
    }

    fn update_status(&self, terminal: bool) {
        let status = self.state.borrow().status;

        self.primary_btn
            .set_css_classes(&["big-btn", "text-button"]);
        self.secondary_btn
            .set_css_classes(&["big-btn", "text-button"]);
        self.primary_btn.set_sensitive(true);
        self.secondary_btn.set_sensitive(true);

        match status {
            Status::Installed => {
                self.secondary_btn.set_label(if terminal {
                    "This app runs in the terminal"
                } else {
                    "Launch"
                });
                self.secondary_btn.set_sensitive(!terminal);
                self.primary_btn.set_label("Remove");
                self.primary_btn
                    .set_css_classes(&["big-btn", "text-button", "destructive-action"]);
            }
            Status::Uninstalling => {
                self.primary_btn.set_label("Uninstalling...");
                self.primary_btn.set_sensitive(false);
            }
            Status::Installing => {
                self.primary_btn.set_label("Installing...");
                self.primary_btn.set_sensitive(false);
            }
            Status::NotInstalled => {
                self.secondary_btn.set_label(if terminal {
                    "This app runs in the terminal"
                } else {
                    "Launch"
                });
                self.secondary_btn.set_sensitive(!terminal);
                self.primary_btn.set_label("Move to the app menu");
                self.primary_btn
                    .set_css_classes(&["big-btn", "text-button", "suggested-action"]);
            }
            Status::PreparingUpdate | Status::Updating => {
                self.primary_btn.set_sensitive(false);
                self.secondary_btn.set_label("Cancel update");
                self.secondary_btn.set_sensitive(status == Status::Updating);
                self.update_btn.set_sensitive(false);
            }
        }
    }

    fn window(&self) -> Option<gtk::Window> {
        util::app_window(&self.root)
    }

    fn show_error(&self, message: &str) {
        let Some(window) = self.window() else {
            eprintln!("{message}");
            return;
        };

        let dialog = adw::MessageDialog::builder()
            .transient_for(&window)
            .heading("Error")
            .body(message)
            .build();
        dialog.add_response("close", "Dismiss");
        dialog.present();
    }

    fn primary_clicked(self: &Rc<Self>) {
        let (status, element) = {
            let state = self.state.borrow();
            (state.status, state.element.clone())
        };

        let Some(element) = element else {
            return;
        };

        match status {
            Status::Installed => self.confirm_uninstall(element),
            Status::NotInstalled => {
                let existing = appimage::list_installed()
                    .into_iter()
                    .find(|installed| installed.name == element.name);

                if existing.is_some() && !self.state.borrow().conflict_resolved {
                    self.show_conflict_dialog(element);
                    return;
                }

                self.install_element(element);
            }
            _ => {}
        }
    }

    fn show_conflict_dialog(self: &Rc<Self>, element: AppElement) {
        let Some(window) = self.window() else {
            return;
        };

        let dialog = adw::MessageDialog::builder()
            .transient_for(&window)
            .heading(format!("Conflict with \"{}\"", element.name))
            .body("There is already an app with the same name, how do you want to proceed?")
            .build();

        dialog.add_response("cancel", "Cancel");
        dialog.add_response("keep", "Keep both");
        dialog.add_response("replace", "Replace");
        dialog.set_response_appearance("cancel", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Suggested);
        dialog.set_close_response("cancel");

        let weak = Rc::downgrade(self);

        dialog.connect_response(None, move |dialog: &adw::MessageDialog, response: &str| {
            dialog.close();
            let Some(page) = weak.upgrade() else {
                return;
            };

            match response {
                "keep" => {
                    if let Some(element) = page.state.borrow_mut().element.as_mut() {
                        element.update_logic = UpdateLogic::Keep;
                    }
                    page.state.borrow_mut().conflict_resolved = true;
                    page.primary_clicked();
                }
                "replace" => {
                    let existing = appimage::list_installed()
                        .into_iter()
                        .find(|installed| installed.name == element.name);

                    if let Some(existing) = existing {
                        if let Some(element) = page.state.borrow_mut().element.as_mut() {
                            element.update_logic = UpdateLogic::Replace;
                            element.updating_from = Some(Box::new(existing));
                        }
                        page.state.borrow_mut().conflict_resolved = true;
                        page.primary_clicked();
                    }
                }
                _ => {}
            }
        });

        dialog.present();
    }

    fn install_element(self: &Rc<Self>, mut element: AppElement) {
        self.state.borrow_mut().status = Status::Installing;
        self.update_status(self.is_terminal());

        let ui = self.ui();

        std::thread::spawn(move || {
            let mut config = Config::load();

            if element.update_logic == UpdateLogic::Replace {
                if let Some(previous) = element.updating_from.as_deref().cloned() {
                    appimage::uninstall(&previous, false, true, &mut config);
                }
            }

            let result = appimage::install_file(&mut element, &mut config).map(|_| element);

            ui.send(move |page| match result {
                Ok(element) => {
                    page.state.borrow_mut().status = Status::Installed;
                    page.emit(DetailEvent::Changed);
                    page.set_element(element);
                }
                Err(error) => {
                    page.state.borrow_mut().status = Status::NotInstalled;
                    page.update_status(page.is_terminal());
                    page.show_error(&error.to_string());
                }
            });
        });
    }

    fn confirm_uninstall(self: &Rc<Self>, element: AppElement) {
        let Some(window) = self.window() else {
            return;
        };

        let dialog = adw::MessageDialog::builder()
            .transient_for(&window)
            .heading("Do you really want to remove this app?")
            .build();
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("remove", "Remove");
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");

        let weak = Rc::downgrade(self);

        dialog.connect_response(None, move |dialog: &adw::MessageDialog, response: &str| {
            dialog.close();
            if response != "remove" {
                return;
            }

            let Some(page) = weak.upgrade() else {
                return;
            };

            page.state.borrow_mut().status = Status::Uninstalling;
            page.update_status(page.is_terminal());

            let element = element.clone();
            let ui = page.ui();

            std::thread::spawn(move || {
                let mut config = Config::load();
                appimage::uninstall(&element, false, true, &mut config);

                ui.send(move |page| {
                    page.state.borrow_mut().status = Status::NotInstalled;
                    page.emit(DetailEvent::Uninstalled);
                });
            });
        });

        dialog.present();
    }

    fn secondary_clicked(self: &Rc<Self>) {
        let (status, element) = {
            let state = self.state.borrow();
            (state.status, state.element.clone())
        };

        let Some(element) = element else {
            return;
        };

        if status == Status::Updating || status == Status::PreparingUpdate {
            if let Some(manager) = self.state.borrow().manager.as_ref() {
                manager.cancel();
            }
            self.state.borrow_mut().status = Status::Installed;
            self.update_status(self.is_terminal());
            return;
        }

        if !element.trusted || self.is_terminal() {
            return;
        }

        let _ = appimage::set_trusted(Path::new(&element.file_path));
        let label = self.secondary_btn.label();
        self.secondary_btn.set_label("Launching...");
        self.secondary_btn.set_sensitive(false);

        if let Err(error) = appimage::launch(&element) {
            self.show_error(&error.to_string());
        }

        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(3, move || {
            if let Some(page) = weak.upgrade() {
                page.secondary_btn
                    .set_label(label.as_deref().unwrap_or("Launch"));
                page.secondary_btn.set_sensitive(true);
            }
            glib::ControlFlow::Break
        });
    }

    fn update_clicked(self: &Rc<Self>) {
        let (element, manager) = {
            let state = self.state.borrow();
            (state.element.clone(), state.manager.clone())
        };

        let (Some(element), Some(manager)) = (element, manager) else {
            return;
        };

        if appimage::is_app_running(&element) {
            self.show_error(&format!(
                "{} is running, please close it before proceeding with the update",
                element.name
            ));
            return;
        }

        manager.reset_cancel();
        self.state.borrow_mut().status = Status::PreparingUpdate;
        self.update_status(self.is_terminal());
        self.update_btn.set_label("Checking updates...");
        self.emit(DetailEvent::UpdateStarted);

        let ui = self.ui();

        std::thread::spawn(move || {
            let mut config = Config::load();
            let mut element = element;

            let mut status_cb = |progress: f32| {
                let label = format!("{} %", (progress * 100.0).round() as i32);
                let ui = ui.clone();

                ui.send(move |page| {
                    if page.state.borrow().status == Status::PreparingUpdate {
                        page.state.borrow_mut().status = Status::Updating;
                        page.update_status(page.is_terminal());
                    }
                    page.update_btn.set_label(&label);
                });
            };

            let result =
                appimage::update_from_url(&mut element, &manager, &mut config, &mut status_cb);

            ui.send(move |page| {
                page.state.borrow_mut().status = Status::Installed;
                page.emit(DetailEvent::UpdateEnded);
                page.update_btn.set_label("Update");
                page.update_btn.set_sensitive(true);

                match result {
                    Ok(Some(element)) => {
                        page.state.borrow_mut().manager = None;
                        page.emit(DetailEvent::Changed);
                        page.set_element(element);
                    }
                    Ok(None) => {
                        page.update_status(page.is_terminal());
                    }
                    Err(error) if error.to_string() == "Download interrupted" => {
                        page.update_status(page.is_terminal());
                    }
                    Err(error) => {
                        page.update_status(page.is_terminal());
                        page.show_error(&error.to_string());
                    }
                }
            });
        });
    }

    fn path_row(&self, element: &AppElement) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title("Path")
            .subtitle(&element.file_path)
            .subtitle_selectable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(
            "gearlever-file-manager-symbolic",
        ));

        let button = gtk::Button::builder()
            .icon_name("gl-arrow2-top-right-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("Open Folder")
            .build();

        let path = Path::new(&element.file_path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        button.connect_clicked(move |_| util::open_folder(&path));

        row.add_suffix(&button);
        row
    }

    fn command_args_row(self: &Rc<Self>, element: &AppElement) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
            .title("Command line arguments")
            .text(&element.exec_arguments)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name("gearlever-cmd-args-symbolic"));

        let weak = Rc::downgrade(self);
        let row_for_error = row.clone();
        row.connect_changed(move |row| {
            let Some(page) = weak.upgrade() else {
                return;
            };

            let text = row.text().replace('\n', "");
            row.remove_css_class("error");

            let generation = {
                let mut state = page.state.borrow_mut();
                state.command_generation += 1;
                state.command_generation
            };

            let weak = Rc::downgrade(&page);
            let row_for_error = row_for_error.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
                if let Some(page) = weak.upgrade() {
                    if page.state.borrow().command_generation == generation {
                        if let Some(element) = page.state.borrow_mut().element.as_mut() {
                            element.exec_arguments = text.clone();
                            if appimage::update_desktop_file(element).is_err() {
                                row_for_error.add_css_class("error");
                            }
                        }
                    }
                }
                glib::ControlFlow::Break
            });
        });

        row
    }

    fn website_row(self: &Rc<Self>, element: &AppElement) -> adw::EntryRow {
        let config = Config::load();
        let app_config = config::get_app_config(&config, &element.file_path);
        let website = config::get_value(&app_config, "website").unwrap_or("");

        let row = adw::EntryRow::builder()
            .title(if website.is_empty() {
                "Add a website"
            } else {
                "Website"
            })
            .text(website)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name("gl-earth-symbolic"));

        let open_btn = gtk::Button::builder()
            .icon_name("gl-arrow2-top-right-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("Open URL")
            .build();
        let weak = Rc::downgrade(self);
        open_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                if let Some(element) = page.element() {
                    let config = Config::load();
                    let app_config = config::get_app_config(&config, &element.file_path);
                    if let Some(url) = config::get_value(&app_config, "website") {
                        if util::url_is_valid(url) {
                            util::open_uri(url);
                        }
                    }
                }
            }
        });
        row.add_suffix(&open_btn);

        let weak = Rc::downgrade(self);
        row.connect_changed(move |row| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            let Some(element) = page.element() else {
                return;
            };

            let text = row.text().trim().to_string();
            row.remove_css_class("error");
            row.remove_css_class("success");

            if !text.is_empty() && !util::url_is_valid(&text) {
                row.add_css_class("error");
                return;
            }

            if !text.is_empty() {
                row.add_css_class("success");
            }

            let mut config = Config::load();
            let mut app_config = config::get_app_config(&config, &element.file_path);

            if let Some(entry) = app_config
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case("website"))
            {
                entry.1 = text;
            } else {
                app_config.push(("website".to_string(), text));
            }

            let _ =
                config::set_app_config(&mut config, &element.file_path, &element.name, &app_config);
        });

        row
    }

    fn reload_row(self: &Rc<Self>) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title("Reload metadata")
            .subtitle("Update information like icon, version and description.\nUseful if the app updated itself.")
            .selectable(false)
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name("gl-refresh-symbolic"));

        let weak = Rc::downgrade(self);
        row.connect_activated(move |_| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            let Some(mut element) = page.element() else {
                return;
            };

            page.show_spinner(true);
            let ui = page.ui();

            std::thread::spawn(move || {
                let mut config = Config::load();
                let result = appimage::reload_metadata(&mut element, &mut config).map(|_| element);

                ui.send(move |page| match result {
                    Ok(element) => {
                        page.emit(DetailEvent::Changed);
                        page.set_element(element);
                    }
                    Err(error) => {
                        page.show_spinner(false);
                        page.show_error(&error.to_string());
                    }
                });
            });
        });

        row
    }

    fn build_update_group(self: &Rc<Self>, element: &AppElement) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Update management")
            .description("Manage update details for this application")
            .build();

        let info_btn = gtk::Button::builder()
            .icon_name("gl-info-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("How it works")
            .build();
        info_btn.connect_clicked(|_| {
            util::open_uri("https://gearlever.mijorus.io/docs/overview");
        });

        let save_btn = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("gearlever-check-plain-symbolic")
                    .label("Save")
                    .build(),
            )
            .sensitive(false)
            .css_classes(["suggested-action"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        header.append(&info_btn);
        header.append(&save_btn);
        group.set_header_suffix(Some(&header));

        let mut config = Config::load();
        let app_config = config::get_update_config(&mut config, &element.file_path);
        let selected_name = config::get_value(&app_config, "manager").unwrap_or("");

        let model = gtk::StringList::new(&["Default"]);
        let mut selected = 0u32;

        for (index, def) in managers::models().iter().enumerate() {
            model.append(def.label);
            if def.name == selected_name {
                selected = index as u32 + 1;
            }
        }

        let source_row = adw::ComboRow::builder()
            .title("Source")
            .subtitle("Select the source type")
            .model(&model)
            .build();
        source_row.set_selected(selected);
        group.add(&source_row);

        *self.source_row.borrow_mut() = Some(source_row.clone());
        *self.save_button.borrow_mut() = Some(save_btn.clone());
        *self.form_group.borrow_mut() = Some(group.clone());

        let weak = Rc::downgrade(self);
        save_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.save_update_source();
            }
        });

        let weak = Rc::downgrade(self);
        source_row.connect_selected_notify(move |row| {
            if let Some(page) = weak.upgrade() {
                page.update_source_changed(row.selected());
            }
        });

        self.refresh_update_form(selected);

        group
    }

    fn selected_manager(&self, selected: u32, element: &AppElement) -> Option<Manager> {
        if selected == 0 {
            let mut config = Config::load();
            return managers::check_url_for_app(element, &mut config)
                .ok()
                .flatten();
        }

        let def = managers::models().get(selected as usize - 1)?;
        let mut config = Config::load();
        let pairs = config::get_update_config(&mut config, &element.file_path);

        Some(Manager {
            def,
            embedded: None,
            element: Some(element.clone()),
            config: pairs,
            cancel: Default::default(),
        })
    }

    fn refresh_update_form(self: &Rc<Self>, selected: u32) {
        let Some(element) = self.element() else {
            return;
        };

        let manager = self.selected_manager(selected, &element);
        self.state.borrow_mut().manager = manager.clone();

        let Some(group) = self.form_group.borrow().clone() else {
            return;
        };

        for row in self.form_rows.borrow_mut().drain(..) {
            match row.value {
                FormValue::Entry(entry) => entry.unparent(),
                FormValue::Switch(row) => row.unparent(),
            }
        }

        let Some(manager) = manager else {
            group.set_description(Some("Manage update details for this application"));
            if let Some(save) = self.save_button.borrow().as_ref() {
                save.set_sensitive(true);
                save.set_visible(true);
            }
            self.update_btn.set_visible(false);
            return;
        };

        if manager.embedded.is_some() {
            group.set_description(Some(&format!(
                "This application includes update information provided by the developer ({})",
                manager.label()
            )));
        } else {
            group.set_description(Some("Manage update details for this application"));
        }

        let mut rows = Vec::new();

        for field in manager.form_fields() {
            match field.kind {
                FormKind::Entry => {
                    let row = adw::EntryRow::builder()
                        .title(field.title)
                        .text(&field.text)
                        .sensitive(field.sensitive)
                        .build();

                    if !field.icon.is_empty() {
                        row.add_prefix(&gtk::Image::from_icon_name(field.icon));
                    }

                    if let Some(save) = self.save_button.borrow().as_ref() {
                        let save = save.clone();
                        row.connect_changed(move |_| save.set_sensitive(true));
                    }

                    group.add(&row);
                    rows.push(FormRow {
                        key: field.key,
                        value: FormValue::Entry(row),
                    });
                }
                FormKind::Switch => {
                    let row = adw::SwitchRow::builder()
                        .title(field.title)
                        .active(field.active)
                        .sensitive(field.sensitive)
                        .build();

                    if let Some(save) = self.save_button.borrow().as_ref() {
                        let save = save.clone();
                        row.connect_active_notify(move |_| save.set_sensitive(true));
                    }

                    group.add(&row);
                    rows.push(FormRow {
                        key: field.key,
                        value: FormValue::Switch(row),
                    });
                }
            }
        }

        *self.form_rows.borrow_mut() = rows;
        self.check_updates();
    }

    fn update_source_changed(self: &Rc<Self>, selected: u32) {
        self.refresh_update_form(selected);
    }

    fn form_config(&self) -> Vec<(String, String)> {
        self.form_rows
            .borrow()
            .iter()
            .map(|row| (row.key.to_string(), row.text()))
            .collect()
    }

    fn save_update_source(self: &Rc<Self>) {
        let Some(element) = self.element() else {
            return;
        };
        let selected = self
            .source_row
            .borrow()
            .as_ref()
            .map(adw::ComboRow::selected)
            .unwrap_or(0);

        let manager = self.state.borrow().manager.clone();

        let Some(manager) = manager else {
            let mut config = Config::load();
            let _ = config::delete_update_config(&mut config, &element.file_path);
            self.flash_saved();
            return;
        };

        let values = if selected == 0 && manager.embedded.is_some() {
            manager.config_pairs().to_vec()
        } else {
            self.form_config()
        };

        let validation_manager = Manager {
            def: manager.def,
            embedded: manager.embedded.clone(),
            element: manager.element.clone(),
            config: values.clone(),
            cancel: manager.cancel.clone(),
        };

        if let Err(error) = validation_manager.validate() {
            if let Some(save) = self.save_button.borrow().as_ref() {
                save.set_sensitive(false);
                save.add_css_class("error");
            }
            self.show_error(&error.to_string());
            return;
        }

        if manager.embedded.is_none() {
            let mut config = Config::load();
            if let Err(error) =
                config::set_update_config(&mut config, &element.file_path, manager.name(), &values)
            {
                self.show_error(&error.to_string());
                return;
            }
        }

        self.state.borrow_mut().manager = Some(validation_manager);
        self.flash_saved();
        self.check_updates();
    }

    fn flash_saved(self: &Rc<Self>) {
        let Some(save) = self.save_button.borrow().clone() else {
            return;
        };

        save.set_sensitive(false);
        save.add_css_class("success");
        save.set_label("Saved");

        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(2, move || {
            if let Some(page) = weak.upgrade() {
                if let Some(save) = page.save_button.borrow().as_ref() {
                    save.remove_css_class("success");
                    save.remove_css_class("error");
                    save.set_child(Some(
                        &adw::ButtonContent::builder()
                            .icon_name("gearlever-check-plain-symbolic")
                            .label("Save")
                            .build(),
                    ));
                }
            }
            glib::ControlFlow::Break
        });
    }

    fn check_updates(self: &Rc<Self>) {
        let manager = self.state.borrow().manager.clone();

        let Some(manager) = manager else {
            self.update_btn.set_visible(false);
            return;
        };

        self.update_btn.set_visible(true);
        self.update_btn.set_label("Checking updates...");
        self.update_btn.set_sensitive(false);

        let ui = self.ui();

        std::thread::spawn(move || {
            if !http::check_internet(3) {
                ui.send(|page| page.update_btn.set_visible(false));
                return;
            }

            let result = manager.is_update_available();

            ui.send(move |page| match result {
                Ok(Some(true)) => {
                    page.update_btn.set_label("Update");
                    page.update_btn.set_sensitive(true);
                }
                Ok(Some(false)) => {
                    page.update_btn.set_label("No updates available");
                    page.update_btn.set_sensitive(false);
                }
                Ok(None) => {
                    page.update_btn.set_label("Release file not found");
                    page.update_btn.set_sensitive(false);
                }
                Err(error) => {
                    page.update_btn.set_label("No updates available");
                    page.update_btn.set_sensitive(false);
                    page.show_error(&error.to_string());
                }
            });
        });
    }

    fn build_env_group(self: &Rc<Self>, element: &AppElement) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Environment variables")
            .description("Add or customize environment for this application")
            .build();

        let add_btn = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("gl-plus-symbolic")
                    .build(),
            )
            .build();

        let save_btn = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("gearlever-check-plain-symbolic")
                    .label("Save")
                    .build(),
            )
            .sensitive(false)
            .css_classes(["suggested-action"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        header.append(&add_btn);
        header.append(&save_btn);
        group.set_header_suffix(Some(&header));

        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card"])
            .margin_top(10)
            .build();
        group.add(&container);

        *self.env_container.borrow_mut() = Some(container.clone());
        *self.env_save_button.borrow_mut() = Some(save_btn.clone());

        for variable in &element.env_variables {
            let (key, value) = variable.split_once('=').unwrap_or((variable, ""));
            self.add_env_row(key, value);
        }

        let weak = Rc::downgrade(self);
        add_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.add_env_row("", "");
            }
        });

        let weak = Rc::downgrade(self);
        save_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.save_env_variables();
            }
        });

        group
    }

    fn add_env_row(self: &Rc<Self>, key: &str, value: &str) {
        let Some(container) = self.env_container.borrow().clone() else {
            return;
        };

        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Center)
            .spacing(10)
            .margin_top(10)
            .margin_bottom(10)
            .build();

        let key_entry = gtk::Entry::builder()
            .placeholder_text("Key")
            .text(key)
            .hexpand(true)
            .build();
        let value_entry = gtk::Entry::builder()
            .placeholder_text("Value")
            .text(value)
            .hexpand(true)
            .sensitive(!key.is_empty())
            .build();
        let delete_btn = gtk::Button::builder()
            .icon_name("gl-user-trash-symbolic")
            .css_classes(["destructive-action"])
            .build();

        row.append(&key_entry);
        row.append(&gtk::Label::new(Some("=")));
        row.append(&value_entry);
        row.append(&delete_btn);
        container.append(&row);

        self.state
            .borrow_mut()
            .env_rows
            .push((key_entry.clone(), value_entry.clone()));

        let weak = Rc::downgrade(self);
        let value_for_key = value_entry.clone();
        key_entry.connect_changed(move |entry| {
            let Some(page) = weak.upgrade() else {
                return;
            };

            let key = entry.text();
            let duplicates = !key.is_empty()
                && page
                    .state
                    .borrow()
                    .env_rows
                    .iter()
                    .filter(|(existing, _)| existing.text() == key)
                    .count()
                    > 1;

            if duplicates {
                entry.add_css_class("error");
            } else {
                entry.remove_css_class("error");
            }

            value_for_key.set_sensitive(!key.is_empty() && !duplicates);
            page.env_changed();
        });

        let weak = Rc::downgrade(self);
        value_entry.connect_changed(move |_| {
            if let Some(page) = weak.upgrade() {
                page.env_changed();
            }
        });

        let weak = Rc::downgrade(self);
        delete_btn.connect_clicked(move |_| {
            let Some(page) = weak.upgrade() else {
                return;
            };

            page.state
                .borrow_mut()
                .env_rows
                .retain(|(existing, _)| existing != &key_entry);

            if let Some(parent) = row.parent() {
                if let Some(container) = parent.downcast_ref::<gtk::Box>() {
                    container.remove(&row);
                }
            }

            page.save_env_variables();
        });
    }

    fn env_changed(&self) {
        let has_errors = self
            .state
            .borrow()
            .env_rows
            .iter()
            .any(|(key, _)| key.has_css_class("error"));

        if let Some(save) = self.env_save_button.borrow().as_ref() {
            save.set_sensitive(!has_errors);
        }
    }

    fn save_env_variables(self: &Rc<Self>) {
        let Some(element) = self.element() else {
            return;
        };

        let mut variables = Vec::new();

        for (key_row, value_row) in self.state.borrow().env_rows.iter() {
            if key_row.has_css_class("error") || value_row.has_css_class("error") {
                continue;
            }

            let key = key_row.text().trim().to_string();
            if key.is_empty() {
                continue;
            }
            let value = shell::quote(value_row.text().trim());
            variables.push(format!("{key}={value}"));
        }

        let mut element = element;
        element.env_variables = variables;

        if let Err(error) = appimage::update_desktop_file(&mut element) {
            self.show_error(&error.to_string());
            return;
        }

        if let Some(element) = self.state.borrow_mut().element.as_mut() {
            element.env_variables = element.env_variables.clone();
        }
        self.state.borrow_mut().element = Some(element);

        if let Some(save) = self.env_save_button.borrow().as_ref() {
            save.set_sensitive(false);
        }
    }

    pub fn set_from_local_file(self: &Rc<Self>, path: &Path) -> bool {
        if !appimage::can_install_file(path) {
            return false;
        }

        match appimage::create_element_from_file(path) {
            Ok(element) => {
                self.set_element(element);
                true
            }
            Err(error) => {
                self.show_error(&error.to_string());
                false
            }
        }
    }
}
