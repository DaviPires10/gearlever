use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};
use libadwaita as adw;

use crate::appimage::{self, AppElement};
use crate::config::Config;
use crate::http;
use crate::managers;

use super::util;

#[derive(Debug)]
pub enum ListEvent {
    Selected(AppElement),
    UpdateAll,
    OpenPreferences,
    OpenWelcome,
}

struct Row {
    element: AppElement,
    row: gtk::ListBoxRow,
    icon_slot: gtk::Box,
    update_badge: gtk::Button,
}

pub struct ListPage {
    pub root: gtk::ScrolledWindow,
    stack: gtk::Stack,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    list: gtk::ListBox,
    rows: RefCell<Vec<Row>>,
    updates_btn: gtk::Button,
    update_all_btn: gtk::Button,
    no_apps_found: gtk::ListBoxRow,
    open_preferences_btn: gtk::Button,
    show_welcome_btn: gtk::Button,
    generation: Cell<u64>,
    handler: RefCell<Option<Box<dyn Fn(ListEvent)>>>,
    ui: RefCell<Option<util::UiChannel<Self>>>,
}

impl ListPage {
    pub fn new() -> Rc<Self> {
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .build();

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();

        let main_box = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let title_row = gtk::Box::builder().spacing(10).margin_bottom(15).build();

        let title = gtk::Label::builder()
            .label("Installed applications")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["title-2"])
            .build();

        let updates_btn = gtk::Button::with_label("Check for updates");
        let update_all_btn = gtk::Button::builder()
            .label("Update all")
            .visible(false)
            .css_classes(["suggested-action"])
            .build();

        title_row.append(&title);
        title_row.append(&updates_btn);
        title_row.append(&update_all_btn);

        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_activate_on_single_click(true);

        let list_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        list_slot.append(&list);

        main_box.append(&title_row);
        main_box.append(&list_slot);

        let clamp = adw::Clamp::builder()
            .child(&main_box)
            .maximum_size(600)
            .margin_top(20)
            .margin_bottom(20)
            .build();

        let clamp_container = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text("Filter installed applications")
            .hexpand(true)
            .build();

        let search_clamp = adw::Clamp::builder()
            .child(&search_entry)
            .maximum_size(600)
            .hexpand(true)
            .margin_top(5)
            .margin_bottom(5)
            .build();

        let search_bar = gtk::SearchBar::builder()
            .margin_bottom(5)
            .child(&search_clamp)
            .build();
        search_bar.connect_entry(&search_entry);

        clamp_container.append(&search_bar);
        clamp_container.append(&clamp);

        let builder = gtk::Builder::from_string(include_str!(
            "../../resources/gtk/empty-list-placeholder.ui"
        ));
        let placeholder = builder
            .object::<gtk::Widget>("target")
            .expect("placeholder target");

        let open_preferences = builder
            .object::<gtk::Button>("open-preferences")
            .expect("open preferences button");
        let show_welcome = builder
            .object::<gtk::Button>("show-welcome-screen")
            .expect("show welcome button");

        let no_apps_found = gtk::ListBoxRow::builder().hexpand(true).build();
        no_apps_found.set_child(Some(
            &gtk::Label::builder()
                .label("No apps found")
                .margin_top(20)
                .margin_bottom(20)
                .css_classes(["app-listbox-item"])
                .build(),
        ));
        no_apps_found.set_visible(false);

        stack.add_named(&clamp_container, Some("list"));
        stack.add_named(&placeholder, Some("placeholder"));
        stack.set_visible_child_name("list");

        root.set_child(Some(&stack));

        let page = Rc::new(Self {
            root,
            stack,
            search_bar,
            search_entry,
            list,
            rows: RefCell::new(Vec::new()),
            updates_btn,
            update_all_btn,
            no_apps_found,
            open_preferences_btn: open_preferences,
            show_welcome_btn: show_welcome,
            generation: Cell::new(0),
            handler: RefCell::new(None),
            ui: RefCell::new(None),
        });

        page.connect_events();
        page
    }

    pub fn set_handler(&self, handler: impl Fn(ListEvent) + 'static) {
        *self.handler.borrow_mut() = Some(Box::new(handler));
    }

    fn emit(&self, event: ListEvent) {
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

        self.search_entry.connect_search_changed(move |_| {
            if let Some(page) = weak.upgrade() {
                page.filter_rows();
            }
        });

        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            let Some(page) = weak.upgrade() else {
                return;
            };

            if row == &page.no_apps_found {
                return;
            }

            let selected = page
                .rows
                .borrow()
                .iter()
                .find(|entry| entry.row == *row)
                .map(|entry| entry.element.clone());

            if let Some(element) = selected {
                page.search_bar.set_search_mode(false);
                page.emit(ListEvent::Selected(element));
            }
        });

        let weak = Rc::downgrade(self);
        self.updates_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.fetch_updates();
            }
        });

        let weak = Rc::downgrade(self);
        self.update_all_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.emit(ListEvent::UpdateAll);
            }
        });

        let weak = Rc::downgrade(self);
        self.open_preferences_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.emit(ListEvent::OpenPreferences);
            }
        });

        let weak = Rc::downgrade(self);
        self.show_welcome_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.emit(ListEvent::OpenWelcome);
            }
        });
    }

    pub fn refresh(&self) {
        self.generation.set(self.generation.get() + 1);
        let generation = self.generation.get();

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.rows.borrow_mut().clear();
        self.update_all_btn.set_visible(false);
        self.updates_btn.set_label("Check for updates");

        let installed = appimage::list_installed();
        let mut installed = installed;
        installed.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

        if installed.is_empty() {
            self.stack.set_visible_child_name("placeholder");
        } else {
            self.stack.set_visible_child_name("list");
        }

        for element in &installed {
            let row = self.create_row(element);
            self.list.append(&row.row);
            self.rows.borrow_mut().push(row);
        }

        self.list.append(&self.no_apps_found);
        self.no_apps_found.set_visible(false);

        let elements = installed;
        self.load_icons(elements, generation);
    }

    fn load_icons(&self, elements: Vec<AppElement>, generation: u64) {
        let ui = self.ui();

        // GTK is main-thread only, so look up theme availability here first.
        let elements: Vec<(AppElement, bool)> = elements
            .into_iter()
            .map(|element| {
                let theme_available = util::theme_icon_available(&element);
                (element, theme_available)
            })
            .collect();

        // Resolve each icon in its own thread so extracting one large AppImage
        // cannot delay the icons of all other rows.
        for (index, (element, theme_available)) in elements.into_iter().enumerate() {
            let ui = ui.clone();

            std::thread::spawn(move || {
                let icon = util::icon_for_element_with_theme(&element, theme_available);

                ui.send(move |page| {
                    if page.generation.get() != generation {
                        return;
                    }

                    let image = util::image_from_spec(&icon);
                    image.set_pixel_size(45);

                    let rows = page.rows.borrow();
                    if let Some(row) = rows.get(index) {
                        util::set_box_child(&row.icon_slot, &image);
                    }
                });
            });
        }
    }

    fn create_row(&self, element: &AppElement) -> Row {
        let row = gtk::ListBoxRow::builder()
            .activatable(true)
            .selectable(false)
            .hexpand(true)
            .build();

        let col = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        col.add_css_class("app-listbox-item");

        let icon_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let placeholder = util::image_from_spec(&util::IconSpec::Missing);
        placeholder.set_pixel_size(45);
        icon_slot.append(&placeholder);
        col.append(&icon_slot);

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

        let mut subtitle_parts = Vec::new();
        if let Some(version) = &element.version {
            subtitle_parts.push(version.clone());
        }
        subtitle_parts.push(util::format_size(element.size));

        let subtitle = gtk::Label::builder()
            .label(subtitle_parts.join(" · "))
            .halign(gtk::Align::Start)
            .margin_top(3)
            .css_classes(["subtitle"])
            .build();
        details.append(&subtitle);

        col.append(&details);

        let update_badge = gtk::Button::builder()
            .icon_name("gl-software-update-available-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .sensitive(false)
            .visible(false)
            .build();
        col.append(&update_badge);

        row.set_child(Some(&col));

        Row {
            element: element.clone(),
            row,
            icon_slot,
            update_badge,
        }
    }

    fn filter_rows(&self) {
        let query = self
            .search_entry
            .text()
            .to_string()
            .to_lowercase()
            .replace(' ', "");
        let mut visible = false;

        for entry in self.rows.borrow().iter() {
            let show = query.is_empty() || entry.element.name.to_lowercase().contains(&query);
            entry.row.set_visible(show);
            visible |= show;
        }

        self.no_apps_found.set_visible(!visible);
    }

    pub fn trigger_search(&self) {
        self.search_bar
            .set_search_mode(!self.search_bar.is_search_mode());

        if self.search_bar.is_search_mode() {
            self.search_entry.grab_focus();
        }
    }

    fn fetch_updates(self: &Rc<Self>) {
        self.update_all_btn.set_visible(false);
        self.updates_btn.set_label("Checking updates...");
        self.updates_btn.set_sensitive(false);

        let elements: Vec<AppElement> = self
            .rows
            .borrow()
            .iter()
            .map(|row| row.element.clone())
            .collect();
        let ui = self.ui();

        std::thread::spawn(move || {
            if !http::check_internet(3) {
                ui.send(move |page| page.no_connection());
                return;
            }

            let mut available = Vec::new();

            for element in elements {
                let mut config = Config::load();
                let manager = managers::check_url_for_app(&element, &mut config)
                    .ok()
                    .flatten();

                let Some(manager) = manager else {
                    continue;
                };

                if manager.is_update_available().ok().flatten() == Some(true) {
                    available.push(element.file_path.clone());
                }
            }

            ui.send(move |page| page.complete_updates(available));
        });
    }

    fn no_connection(self: &Rc<Self>) {
        self.updates_btn.set_label("No Connection");
        self.updates_btn.add_css_class("destructive-action");
        self.updates_btn.set_sensitive(true);

        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(3, move || {
            if let Some(page) = weak.upgrade() {
                page.updates_btn.set_label("Check for updates");
                page.updates_btn.remove_css_class("destructive-action");
            }
            glib::ControlFlow::Break
        });
    }

    fn complete_updates(&self, available: Vec<String>) {
        for entry in self.rows.borrow().iter() {
            if available.contains(&entry.element.file_path) {
                entry.update_badge.set_visible(true);
            }
        }

        self.updates_btn.set_sensitive(true);
        self.update_all_btn.set_visible(!available.is_empty());

        if available.is_empty() {
            self.updates_btn.set_label("No updates found");
        } else {
            self.updates_btn.set_label("Check for updates");
        }
    }
}
