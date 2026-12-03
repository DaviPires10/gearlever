use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::appimage::{self, AppElement};

#[derive(Clone, Debug)]
pub enum IconSpec {
    File(PathBuf),
    Name(String),
    Missing,
}

pub fn theme_has_icon(name: &str) -> bool {
    gdk::Display::default()
        .map(|display| gtk::IconTheme::for_display(&display).has_icon(name))
        .unwrap_or(false)
}

/// Icon copied from the AppImage's `.DirIcon` during integration. The desktop
/// entry usually points at it, but older integrations may only keep the name.
fn installed_icon(element: &AppElement) -> Option<PathBuf> {
    let desktop_path = element.desktop_file_path.as_deref()?;
    let stem = Path::new(desktop_path).file_stem()?.to_string_lossy();
    let icons_folder = crate::settings::appimages_folder().join(".icons");

    for extension in ["", ".png", ".svg", ".xpm"] {
        let candidate = icons_folder.join(format!("{stem}{extension}"));

        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

/// Pick an icon for an AppImage, preferring the `.DirIcon` bundled inside the
/// AppImage over icon-theme lookups.
pub fn icon_for_element(element: &AppElement) -> IconSpec {
    if element.installed {
        if let Some(icon) = installed_icon(element) {
            return IconSpec::File(icon);
        }
    }

    if let Some(desktop) = &element.desktop {
        let icon = desktop.icon();

        if icon.contains('/') && Path::new(&icon).is_file() {
            return IconSpec::File(PathBuf::from(icon));
        }
    }

    if !element.file_path.is_empty() {
        if let Ok(extracted) = appimage::load_metadata(Path::new(&element.file_path)) {
            if let Some(icon) = extracted.icon_file {
                if icon.is_file() {
                    return IconSpec::File(icon);
                }
            }
        }
    }

    if let Some(desktop) = &element.desktop {
        let icon = desktop.icon();

        if !icon.is_empty() && icon != "applications-other" && theme_has_icon(&icon) {
            return IconSpec::Name(icon);
        }
    }

    IconSpec::Missing
}

pub fn image_from_spec(spec: &IconSpec) -> gtk::Image {
    match spec {
        IconSpec::File(path) => gtk::Image::from_file(path),
        IconSpec::Name(name) => gtk::Image::from_icon_name(name),
        IconSpec::Missing => gtk::Image::from_icon_name("gl-application-x-executable-symbolic"),
    }
}

pub fn format_size(bytes: u64) -> String {
    const SUFFIXES: [&str; 9] = ["B", "KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"];

    if bytes < 1024 {
        return format!("{bytes}B");
    }

    let mut value = bytes as f64;
    let mut index = 0usize;

    while value >= 1024.0 && index + 1 < SUFFIXES.len() {
        value /= 1024.0;
        index += 1;
    }

    format!("{value:.1} {}", SUFFIXES[index])
}

pub fn url_is_valid(url: &str) -> bool {
    let url = url.to_lowercase();
    url.starts_with("http://") || url.starts_with("https://")
}

pub fn open_uri(uri: &str) {
    if uri.is_empty() {
        return;
    }

    let _ = gio::AppInfo::launch_default_for_uri(uri, None::<&gio::AppLaunchContext>);
}

pub fn open_path(path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }

    let file = gio::File::for_path(path);
    let launcher = gtk::FileLauncher::new(Some(&file));
    launcher.launch(None::<&gtk::Window>, None::<&gio::Cancellable>, |_| {});
}

pub fn open_folder(path: &Path) {
    open_path(path);
}

/// A channel that lets worker threads schedule work on the GTK main thread.
///
/// Worker threads only send closures that capture `Send` data; the page itself
/// is upgraded on the main thread, so no `Rc` ever crosses a thread boundary.
pub struct UiChannel<T: 'static> {
    sender: async_channel::Sender<Box<dyn FnOnce(&Rc<T>) + Send>>,
}

impl<T: 'static> Clone for UiChannel<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
        }
    }
}

impl<T: 'static> UiChannel<T> {
    pub fn new(weak: Weak<T>) -> Self {
        let (sender, receiver) = async_channel::unbounded::<Box<dyn FnOnce(&Rc<T>) + Send>>();

        glib::MainContext::default().spawn_local(async move {
            while let Ok(task) = receiver.recv().await {
                if let Some(page) = weak.upgrade() {
                    task(&page);
                }
            }
        });

        Self { sender }
    }

    pub fn send<F>(&self, task: F)
    where
        F: FnOnce(&Rc<T>) + Send + 'static,
    {
        let _ = self.sender.send(Box::new(task));
    }
}

pub fn build_from_ui(xml: &str) -> gtk::Builder {
    gtk::Builder::from_string(xml)
}

pub fn set_box_child(container: &gtk::Box, child: &impl IsA<gtk::Widget>) {
    while let Some(existing) = container.first_child() {
        container.remove(&existing);
    }
    container.append(child);
}

pub fn remove_children(container: &impl IsA<gtk::Widget>) {
    let widget = container.as_ref();

    while let Some(child) = widget.first_child() {
        if let Some(boxed) = widget.downcast_ref::<gtk::Box>() {
            boxed.remove(&child);
        } else if let Some(list) = widget.downcast_ref::<gtk::ListBox>() {
            list.remove(&child);
        } else {
            child.unparent();
        }
    }
}

pub fn setup_icon_theme() {
    let Some(display) = gdk::Display::default() else {
        return;
    };

    let theme = gtk::IconTheme::for_display(&display);
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest.join("data/icons"),
        manifest.join("resources/icons"),
        manifest.join("resources"),
    ];

    for path in candidates {
        if path.is_dir() {
            theme.add_search_path(path);
        }
    }
}

pub fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("../../resources/assets/style.css"));

    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

pub fn app_window(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    widget.root().and_downcast::<gtk::Window>()
}
