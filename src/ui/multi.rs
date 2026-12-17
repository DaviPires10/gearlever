use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use adw::prelude::*;
use gtk::pango;
use gtk::prelude::*;
use libadwaita as adw;

use crate::appimage::{self, AppElement, UpdateLogic};
use crate::config::Config;
use crate::managers;

use super::util;

#[derive(Debug)]
pub enum MultiInstallEvent {
    ShowDetails(AppElement),
    Back,
}

struct InstallRow {
    element: AppElement,
    row: gtk::ListBoxRow,
}

pub struct MultiInstall {
    pub root: gtk::ScrolledWindow,
    list: gtk::ListBox,
    install_all_btn: gtk::Button,
    warning: gtk::Button,
    progress: gtk::ProgressBar,
    elements: RefCell<Vec<InstallRow>>,
    busy: Cell<bool>,
    handler: RefCell<Option<Box<dyn Fn(MultiInstallEvent)>>>,
    ui: RefCell<Option<util::UiChannel<Self>>>,
}

impl MultiInstall {
    pub fn new() -> Rc<Self> {
        let root = gtk::ScrolledWindow::new();

        let main_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(30)
            .margin_bottom(10)
            .margin_start(20)
            .margin_end(20)
            .spacing(20)
            .build();

        let install_all_btn = gtk::Button::builder()
            .label("Move all to the app menu")
            .halign(gtk::Align::Center)
            .css_classes(["suggested-action"])
            .build();

        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");

        let warning = gtk::Button::builder()
            .visible(false)
            .sensitive(false)
            .halign(gtk::Align::Center)
            .css_classes(["flat"])
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("gl-info-symbolic")
                    .label("Some apps are already installed")
                    .build(),
            )
            .build();

        main_box.append(&install_all_btn);
        main_box.append(&list);
        main_box.append(&warning);

        let clamp = adw::Clamp::builder().child(&main_box).build();

        let overlay = gtk::Overlay::builder().child(&clamp).build();
        let progress = gtk::ProgressBar::builder()
            .fraction(1.0)
            .css_classes(["osd", "horizontal", "top"])
            .build();
        overlay.add_overlay(&progress);
        overlay.set_clip_overlay(&progress, true);

        root.set_child(Some(&overlay));

        let page = Rc::new(Self {
            root,
            list,
            install_all_btn,
            warning,
            progress,
            elements: RefCell::new(Vec::new()),
            busy: Cell::new(false),
            handler: RefCell::new(None),
            ui: RefCell::new(None),
        });

        *page.ui.borrow_mut() = Some(util::UiChannel::new(Rc::downgrade(&page)));

        let weak = Rc::downgrade(&page);
        page.install_all_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.show_confirmation();
            }
        });

        page
    }

    pub fn set_handler(&self, handler: impl Fn(MultiInstallEvent) + 'static) {
        *self.handler.borrow_mut() = Some(Box::new(handler));
    }

    fn emit(&self, event: MultiInstallEvent) {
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

    pub fn set_from_paths(self: &Rc<Self>, paths: Vec<PathBuf>) -> bool {
        if self.busy.get() {
            return true;
        }

        let installable: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| appimage::can_install_file(path))
            .collect();

        if installable.is_empty() {
            return false;
        }

        self.busy.set(true);
        self.progress.set_visible(true);
        self.progress.set_fraction(0.0);
        self.warning.set_visible(false);
        self.install_all_btn.set_sensitive(false);

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.elements.borrow_mut().clear();

        let ui = self.ui();
        let total = installable.len();

        std::thread::spawn(move || {
            for path in installable.into_iter() {
                let mut element = match appimage::create_element_from_file(&path) {
                    Ok(element) => element,
                    Err(_) => continue,
                };

                element.update_logic = UpdateLogic::Keep;
                let _ = appimage::refresh_data(&mut element);

                let ui = ui.clone();
                ui.send(move |page| {
                    let icon = util::icon_for_element(&element);
                    let row = page.create_row(&element, &icon);
                    page.list.append(&row.row);
                    page.elements.borrow_mut().push(row);

                    let fraction = page.elements.borrow().len() as f64 / total as f64;
                    page.progress.set_fraction(fraction);

                    if fraction >= 1.0 {
                        page.finish_loading();
                    }
                });
            }

            let ui = ui.clone();
            ui.send(|page| page.finish_loading());
        });

        true
    }

    fn finish_loading(self: &Rc<Self>) {
        if !self.busy.get() {
            return;
        }

        self.busy.set(false);
        self.progress.set_visible(false);

        let not_installed = self
            .elements
            .borrow()
            .iter()
            .filter(|row| !row.element.installed)
            .count();
        let already_installed = self
            .elements
            .borrow()
            .iter()
            .any(|row| row.element.installed);

        self.install_all_btn.set_sensitive(not_installed > 0);
        self.warning.set_visible(already_installed);
    }

    fn create_row(self: &Rc<Self>, element: &AppElement, icon: &util::IconSpec) -> InstallRow {
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .build();

        let container = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        container.add_css_class("app-listbox-item");

        let image = util::image_from_spec(icon);
        image.set_pixel_size(45);
        container.append(&image);

        let details = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let name = gtk::Label::builder()
            .label(&element.name)
            .halign(gtk::Align::Start)
            .css_classes(["heading"])
            .max_width_chars(70)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        details.append(&name);

        if !element.description.is_empty() {
            let description = gtk::Label::builder()
                .label(&element.description)
                .halign(gtk::Align::Start)
                .lines(1)
                .max_width_chars(100)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            details.append(&description);
        }

        container.append(&details);

        let details_btn = gtk::Button::builder()
            .icon_name("gl-right-symbolic")
            .valign(gtk::Align::Center)
            .build();
        container.append(&details_btn);

        row.set_child(Some(&container));

        if element.installed {
            row.set_opacity(0.5);
        }

        let weak = Rc::downgrade(self);
        let element_for_button = element.clone();
        details_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.emit(MultiInstallEvent::ShowDetails(element_for_button.clone()));
            }
        });

        InstallRow {
            element: element.clone(),
            row,
        }
    }

    fn show_confirmation(self: &Rc<Self>) {
        let Some(window) = util::app_window(&self.root) else {
            return;
        };

        let dialog = adw::MessageDialog::builder()
            .transient_for(&window)
            .heading("Do you really want to move all the apps to the menu?")
            .build();

        dialog.add_response("cancel", "Cancel");
        dialog.add_response("confirm", "Proceed");
        dialog.set_response_appearance("confirm", adw::ResponseAppearance::Suggested);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let checkbox = gtk::CheckButton::with_label("I have verified the source of the apps");
        checkbox.set_halign(gtk::Align::Center);
        body.append(&checkbox);
        dialog.set_extra_child(Some(&body));

        let weak = Rc::downgrade(self);
        let checkbox_for_response = checkbox.clone();
        dialog.connect_response(None, move |dialog: &adw::MessageDialog, response: &str| {
            dialog.close();

            if response != "confirm" || !checkbox_for_response.is_active() {
                return;
            }

            let Some(page) = weak.upgrade() else {
                return;
            };

            page.install_all();
        });

        dialog.present();
    }

    fn install_all(self: &Rc<Self>) {
        let elements: Vec<AppElement> = self
            .elements
            .borrow()
            .iter()
            .filter(|row| !row.element.installed)
            .map(|row| row.element.clone())
            .collect();

        self.install_all_btn.set_sensitive(false);
        let ui = self.ui();

        std::thread::spawn(move || {
            let mut config = Config::load();

            for mut element in elements {
                let _ = appimage::set_trusted(std::path::Path::new(&element.file_path));
                element.trusted = true;
                let _ = appimage::install_file(&mut element, &mut config);
            }

            ui.send(|page| {
                page.busy.set(false);
                page.emit(MultiInstallEvent::Back);
            });
        });
    }
}

#[derive(Debug)]
pub enum MultiUpdateEvent {
    Back,
}

struct UpdateRow {
    element: AppElement,
    row: gtk::ListBoxRow,
}

pub struct MultiUpdate {
    pub root: gtk::ScrolledWindow,
    list: gtk::ListBox,
    progress: gtk::ProgressBar,
    cancel_btn: gtk::Button,
    rows: RefCell<Vec<UpdateRow>>,
    green_light: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    handler: RefCell<Option<Box<dyn Fn(MultiUpdateEvent)>>>,
    ui: RefCell<Option<util::UiChannel<Self>>>,
}

impl MultiUpdate {
    pub fn new() -> Rc<Self> {
        let view_box = gtk::Box::new(gtk::Orientation::Vertical, 10);

        let progress = gtk::ProgressBar::builder()
            .fraction(1.0)
            .css_classes(["osd", "horizontal", "top"])
            .build();

        let main_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(30)
            .margin_bottom(10)
            .margin_start(20)
            .margin_end(20)
            .spacing(20)
            .build();

        let cancel_btn = gtk::Button::builder()
            .label("Cancel update")
            .halign(gtk::Align::Center)
            .build();

        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");

        main_box.append(&cancel_btn);
        main_box.append(&list);

        let clamp = adw::Clamp::builder().child(&main_box).build();

        view_box.append(&progress);
        view_box.append(&clamp);

        let root = gtk::ScrolledWindow::new();
        root.set_child(Some(&view_box));

        let page = Rc::new(Self {
            root,
            list,
            progress,
            cancel_btn,
            rows: RefCell::new(Vec::new()),
            green_light: Arc::new(AtomicBool::new(true)),
            cancel: Arc::new(AtomicBool::new(false)),
            handler: RefCell::new(None),
            ui: RefCell::new(None),
        });

        *page.ui.borrow_mut() = Some(util::UiChannel::new(Rc::downgrade(&page)));

        let weak = Rc::downgrade(&page);
        page.cancel_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.green_light.store(false, Ordering::Relaxed);
                page.cancel.store(true, Ordering::Relaxed);
            }
        });

        page
    }

    pub fn set_handler(&self, handler: impl Fn(MultiUpdateEvent) + 'static) {
        *self.handler.borrow_mut() = Some(Box::new(handler));
    }

    fn emit(&self, event: MultiUpdateEvent) {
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

    pub fn start(self: &Rc<Self>) {
        self.green_light.store(true, Ordering::Relaxed);
        self.cancel.store(false, Ordering::Relaxed);
        self.progress.set_fraction(0.0);

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.rows.borrow_mut().clear();

        let ui = self.ui();
        let green_light = self.green_light.clone();
        let cancel = self.cancel.clone();

        std::thread::spawn(move || {
            let mut updatable = Vec::new();

            for element in appimage::list_installed() {
                let mut config = Config::load();
                let manager = managers::check_url_for_app(&element, &mut config)
                    .ok()
                    .flatten();

                let Some(manager) = manager else {
                    continue;
                };

                if !appimage::is_app_running(&element)
                    && manager.is_update_available().ok().flatten() == Some(true)
                {
                    updatable.push((element, manager));
                }
            }

            let total = updatable.len();

            for (index, (element, mut manager)) in updatable.into_iter().enumerate() {
                manager.cancel = cancel.clone();
                let ui_row = ui.clone();
                let element_for_row = element.clone();

                ui_row.send(move |page| {
                    let icon = util::icon_for_element(&element_for_row);
                    let row = page.create_row(&element_for_row, &icon);
                    page.list.append(&row.row);
                    page.rows.borrow_mut().push(row);
                });

                if !green_light.load(Ordering::Relaxed) {
                    break;
                }

                let mut element = element;
                let mut config = Config::load();
                let ui_cb = ui.clone();

                let mut status_cb = move |progress: f32| {
                    let fraction = if total == 0 {
                        1.0
                    } else {
                        (index as f32 + progress) / total as f32
                    };
                    let ui = ui_cb.clone();

                    ui.send(move |page| {
                        page.progress.set_fraction(fraction as f64);
                    });
                };

                let result =
                    appimage::update_from_url(&mut element, &manager, &mut config, &mut status_cb);

                if let Ok(Some(element)) = result {
                    let ui = ui.clone();
                    ui.send(move |page| {
                        for row in page.rows.borrow().iter() {
                            if row.element.file_path == element.file_path {
                                row.row.set_opacity(1.0);
                                break;
                            }
                        }
                    });
                }
            }

            ui.send(|page| {
                page.progress.set_fraction(1.0);
                page.emit(MultiUpdateEvent::Back);
            });
        });
    }

    fn create_row(self: &Rc<Self>, element: &AppElement, icon: &util::IconSpec) -> UpdateRow {
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .build();

        let container = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        container.add_css_class("app-listbox-item");

        let image = util::image_from_spec(icon);
        image.set_pixel_size(45);
        container.append(&image);

        let details = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let name = gtk::Label::builder()
            .label(&element.name)
            .halign(gtk::Align::Start)
            .css_classes(["heading"])
            .max_width_chars(70)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        details.append(&name);

        if !element.description.is_empty() {
            let description = gtk::Label::builder()
                .label(&element.description)
                .halign(gtk::Align::Start)
                .lines(1)
                .max_width_chars(100)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            details.append(&description);
        }

        container.append(&details);
        row.set_child(Some(&container));
        row.set_opacity(0.5);

        UpdateRow {
            element: element.clone(),
            row,
        }
    }
}
