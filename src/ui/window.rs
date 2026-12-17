use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use libadwaita as adw;

use crate::appimage;
use crate::paths;
use crate::settings;

use super::details::{DetailEvent, Details};
use super::list::{ListEvent, ListPage};
use super::multi::{MultiInstall, MultiInstallEvent, MultiUpdate, MultiUpdateEvent};
use super::{preferences, util, welcome};

pub struct MainWindow {
    pub window: adw::ApplicationWindow,
    stack: gtk::Stack,
    left_button: gtk::Button,
    open_content: adw::ButtonContent,
    back_content: adw::ButtonContent,
    search_btn: gtk::Button,
    menu_btn: gtk::MenuButton,
    title_widget: adw::ViewSwitcherTitle,
    toast_overlay: adw::ToastOverlay,
    list: Rc<ListPage>,
    details: Rc<Details>,
    multi_install: Rc<MultiInstall>,
    multi_update: Rc<MultiUpdate>,
    selected_files_count: Cell<usize>,
    from_file: Cell<bool>,
    previous_page: RefCell<Option<String>>,
}

impl MainWindow {
    pub fn new(application: &adw::Application) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title("Gear lever")
            .default_width(700)
            .default_height(700)
            .build();

        let header = adw::HeaderBar::new();

        let open_content = adw::ButtonContent::builder()
            .icon_name("gl-plus-symbolic")
            .label("Open")
            .tooltip_text("Open a new AppImage")
            .build();

        let left_button = gtk::Button::builder().child(&open_content).build();

        let back_content = adw::ButtonContent::builder()
            .icon_name("gl-left-symbolic")
            .build();

        let search_btn = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("gl-loupe-large-symbolic")
                    .build(),
            )
            .build();

        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some("_Preferences"), Some("app.preferences"));
        section.append(Some("_Open Log File"), Some("app.open-log-file"));
        section.append(Some("_Show tutorial"), Some("app.open-welcome-screen"));
        section.append(Some("_About Gear lever"), Some("app.about"));
        menu.append_section(None, &section);

        let menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .build();

        header.pack_start(&left_button);
        header.pack_end(&menu_btn);
        header.pack_end(&search_btn);

        let list = ListPage::new();
        let details = Details::new();
        let multi_install = MultiInstall::new();
        let multi_update = MultiUpdate::new();

        let view_stack = adw::ViewStack::new();
        let list_widget: &gtk::Widget = list.root.upcast_ref();
        view_stack.add_titled(list_widget, Some("installed"), "Installed");
        view_stack
            .page(list_widget)
            .set_icon_name(Some("gearlever-computer-symbolic"));

        let title_widget = adw::ViewSwitcherTitle::builder()
            .stack(&view_stack)
            .title("Gear lever")
            .build();
        header.set_title_widget(Some(&title_widget));

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .build();

        let view_stack_widget: &gtk::Widget = view_stack.upcast_ref();
        let details_widget: &gtk::Widget = details.root.upcast_ref();
        let multi_install_widget: &gtk::Widget = multi_install.root.upcast_ref();
        let multi_update_widget: &gtk::Widget = multi_update.root.upcast_ref();

        stack.add_named(view_stack_widget, Some("list"));
        stack.add_named(details_widget, Some("details"));
        stack.add_named(multi_install_widget, Some("multi-install"));
        stack.add_named(multi_update_widget, Some("multi-update"));

        let drag_builder = util::build_from_ui(include_str!("../../resources/gtk/drag-drop.ui"));
        let drag_page = drag_builder
            .object::<gtk::Widget>("drag-drop")
            .expect("drag drop page");
        stack.add_named(&drag_page, Some("drag-drop"));

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&stack));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&toast_overlay));
        window.set_content(Some(&toolbar));

        let page = Rc::new(Self {
            window,
            stack,
            left_button,
            open_content,
            back_content,
            search_btn,
            menu_btn,
            title_widget,
            toast_overlay,
            list,
            details,
            multi_install,
            multi_update,
            selected_files_count: Cell::new(0),
            from_file: Cell::new(false),
            previous_page: RefCell::new(None),
        });

        page.connect_events();
        page.update_header();

        if settings::boolean("is-maximized", false) {
            page.window.maximize();
        }

        page
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn set_from_file(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.from_file.set(true);
        self.open_paths(paths);
    }

    fn connect_events(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.left_button.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.left_clicked();
            }
        });

        let weak = Rc::downgrade(self);
        self.search_btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.list.trigger_search();
            }
        });

        let weak = Rc::downgrade(self);
        self.list.set_handler(move |event| {
            if let Some(page) = weak.upgrade() {
                page.handle_list_event(event);
            }
        });

        let weak = Rc::downgrade(self);
        self.details.set_handler(move |event| {
            if let Some(page) = weak.upgrade() {
                page.handle_detail_event(event);
            }
        });

        let weak = Rc::downgrade(self);
        self.multi_install.set_handler(move |event| {
            if let Some(page) = weak.upgrade() {
                page.handle_multi_install_event(event);
            }
        });

        let weak = Rc::downgrade(self);
        self.multi_update.set_handler(move |event| {
            if let Some(page) = weak.upgrade() {
                page.handle_multi_update_event(event);
            }
        });

        let weak = Rc::downgrade(self);
        let drop_target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        drop_target.connect_drop(move |_, value, _, _| {
            let Some(page) = weak.upgrade() else {
                return false;
            };

            let Ok(files) = value.get::<gdk::FileList>() else {
                return false;
            };

            let paths: Vec<PathBuf> = files
                .files()
                .into_iter()
                .filter_map(|file| file.path())
                .collect();

            if paths.is_empty() {
                return false;
            }

            page.from_file.set(false);
            page.open_paths(paths);
            true
        });

        let weak = Rc::downgrade(self);
        drop_target.connect_enter(move |_, _, _| {
            if let Some(page) = weak.upgrade() {
                let current = page.stack.visible_child_name().map(|name| name.to_string());
                *page.previous_page.borrow_mut() = current;
                page.stack.set_visible_child_name("drag-drop");
            }
            gdk::DragAction::COPY
        });

        let weak = Rc::downgrade(self);
        drop_target.connect_leave(move |_| {
            if let Some(page) = weak.upgrade() {
                let previous = page
                    .previous_page
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| "list".to_string());
                page.stack.set_visible_child_name(&previous);
            }
        });

        self.stack.add_controller(drop_target);

        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let _ = std::fs::remove_dir_all(paths::tmp_dir());
            let _ = &weak;
            glib::Propagation::Proceed
        });

        let weak = Rc::downgrade(self);
        self.window.connect_maximized_notify(move |window| {
            if weak.upgrade().is_some() {
                settings::set_boolean("is-maximized", window.is_maximized());
            }
        });

        self.list.refresh();
    }

    fn update_header(&self) {
        let page = self
            .stack
            .visible_child_name()
            .map(|name| name.to_string())
            .unwrap_or_else(|| "list".to_string());

        let list_page = page == "list";
        let update_page = page == "multi-update";

        self.left_button.set_visible(!update_page);
        self.left_button.set_sensitive(true);
        self.search_btn.set_visible(list_page);
        self.title_widget
            .set_visible(page != "details" && !update_page);

        if list_page {
            self.left_button.set_child(Some(&self.open_content));
        } else if page == "details" || page == "multi-install" {
            self.left_button.set_child(Some(&self.back_content));
        }

        if self.from_file.get() {
            self.left_button.set_visible(false);
            self.menu_btn.set_visible(false);
        } else {
            self.menu_btn.set_visible(true);
        }
    }

    fn set_page(&self, page: &str) {
        self.stack.set_visible_child_name(page);
        self.update_header();

        if page == "list" {
            self.list.refresh();
        }
    }

    fn left_clicked(self: &Rc<Self>) {
        let page = self
            .stack
            .visible_child_name()
            .map(|name| name.to_string())
            .unwrap_or_default();

        match page.as_str() {
            "details" => {
                if self.selected_files_count.get() > 1 {
                    self.set_page("multi-install");
                } else {
                    self.from_file.set(false);
                    self.set_page("list");
                }
            }
            "multi-install" | "multi-update" => {
                self.from_file.set(false);
                self.set_page("list");
            }
            _ => self.open_file_chooser(),
        }
    }

    fn handle_list_event(self: &Rc<Self>, event: ListEvent) {
        match event {
            ListEvent::Selected(element) => {
                self.selected_files_count.set(0);
                self.from_file.set(false);
                self.details.set_minimal_ui(false);
                self.window.set_resizable(true);
                self.details.set_element(element);
                self.set_page("details");
            }
            ListEvent::UpdateAll => {
                self.set_page("multi-update");
                self.multi_update.start();
            }
            ListEvent::OpenPreferences => self.open_preferences(),
            ListEvent::OpenWelcome => self.open_welcome(),
        }
    }

    fn handle_detail_event(self: &Rc<Self>, event: DetailEvent) {
        match event {
            DetailEvent::Uninstalled => {
                self.list.refresh();
                if self.from_file.get() {
                    self.window.close();
                } else {
                    self.set_page("list");
                }
            }
            DetailEvent::Changed => self.list.refresh(),
            DetailEvent::UpdateStarted => {
                self.left_button.set_visible(false);
                self.left_button.set_sensitive(false);
            }
            DetailEvent::UpdateEnded => {
                self.left_button.set_sensitive(true);
                self.update_header();
            }
        }
    }

    fn handle_multi_install_event(self: &Rc<Self>, event: MultiInstallEvent) {
        match event {
            MultiInstallEvent::ShowDetails(element) => {
                self.details.set_minimal_ui(false);
                self.window.set_resizable(true);
                self.details.set_element(element);
                self.set_page("details");
            }
            MultiInstallEvent::Back => {
                self.list.refresh();
                self.set_page("list");
            }
        }
    }

    fn handle_multi_update_event(self: &Rc<Self>, event: MultiUpdateEvent) {
        match event {
            MultiUpdateEvent::Back => {
                self.list.refresh();
                self.set_page("list");
            }
        }
    }

    fn open_paths(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let installable: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| appimage::can_install_file(path))
            .collect();

        if installable.is_empty() {
            self.toast("Unsupported file type: Gear lever can't handle these types of files.");
            return;
        }

        self.selected_files_count.set(installable.len());

        if installable.len() == 1 {
            if self.details.set_from_local_file(&installable[0]) {
                self.set_page("details");

                if self.from_file.get() {
                    if settings::boolean("preview-minimal-ui", true) {
                        self.details.set_minimal_ui(true);
                        self.window.set_default_size(-1, -1);
                        self.window.set_resizable(false);
                    }
                    self.left_button.set_visible(false);
                    self.menu_btn.set_visible(false);
                } else {
                    self.details.set_minimal_ui(false);
                    self.window.set_resizable(true);
                }
                return;
            }
        } else if self.multi_install.set_from_paths(installable) {
            self.set_page("multi-install");

            if self.from_file.get() {
                self.left_button.set_visible(false);
                self.menu_btn.set_visible(false);
            }
            return;
        }

        self.toast("Unsupported file type: Gear lever can't handle these types of files.");
    }

    pub fn open_file_chooser(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("Open a file")
            .modal(true)
            .build();

        let weak = Rc::downgrade(self);
        dialog.open_multiple(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| {
                let Some(page) = weak.upgrade() else {
                    return;
                };

                let Ok(files) = result else {
                    return;
                };

                let paths: Vec<PathBuf> = (0..files.n_items())
                    .filter_map(|index| files.item(index))
                    .filter_map(|item| item.downcast::<gio::File>().ok())
                    .filter_map(|file| file.path())
                    .collect();

                if !paths.is_empty() {
                    page.from_file.set(false);
                    page.open_paths(paths);
                }
            },
        );
    }

    fn toast(&self, message: &str) {
        self.toast_overlay.add_toast(adw::Toast::new(message));
    }

    pub fn open_preferences(self: &Rc<Self>) {
        preferences::present(Some(self.window.upcast_ref()));
    }

    pub fn open_welcome(self: &Rc<Self>) {
        welcome::present(Some(&self.window));
    }
}
