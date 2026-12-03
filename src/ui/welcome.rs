use std::path::PathBuf;

use adw::prelude::*;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::paths;
use crate::settings;

use super::{preferences, util};

pub fn present(parent: Option<&impl IsA<gtk::Widget>>) {
    let dialog = adw::Dialog::builder()
        .content_width(600)
        .content_height(600)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();

    let carousel = adw::Carousel::builder().spacing(200).build();
    let dots = adw::CarouselIndicatorDots::new();
    dots.set_carousel(Some(&carousel));
    header.set_title_widget(Some(&dots));
    toolbar.add_top_bar(&header);

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&carousel));

    let left_button = gtk::Button::builder()
        .icon_name("go-previous")
        .css_classes(["circular"])
        .sensitive(false)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .margin_start(20)
        .build();

    let right_button = gtk::Button::builder()
        .icon_name("go-next")
        .css_classes(["circular"])
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .margin_end(20)
        .build();

    overlay.add_overlay(&left_button);
    overlay.add_overlay(&right_button);

    let first = util::build_from_ui(include_str!("../../resources/gtk/tutorial/1.ui"));
    let second = util::build_from_ui(include_str!("../../resources/gtk/tutorial/2.ui"));
    let third = util::build_from_ui(include_str!("../../resources/gtk/tutorial/3.ui"));
    let last = util::build_from_ui(include_str!("../../resources/gtk/tutorial/last.ui"));

    let pages: Vec<gtk::Widget> = [&first, &second, &third, &last]
        .into_iter()
        .filter_map(|builder| builder.object::<gtk::Widget>("target"))
        .collect();

    for page in &pages {
        carousel.append(page);
    }

    let location = settings::appimages_folder().to_string_lossy().to_string();
    if let Some(label) = second.object::<gtk::Label>("location-label") {
        label.set_label(&label.label().replace("{location}", &location));
    }

    if let Some(button) = second.object::<gtk::Button>("open-preferences") {
        let dialog_for_preferences = dialog.clone();
        button.connect_clicked(move |_| {
            let parent = dialog_for_preferences.root().and_downcast::<gtk::Window>();
            preferences::present(parent.as_ref());
        });
    }

    let demo_folder = demo_folder();

    if let Some(button) = third.object::<gtk::Button>("open-demo-folder") {
        let folder = demo_folder.clone();
        button.connect_clicked(move |_| {
            util::open_folder(&folder);
        });
    }

    if let Some(button) = last.object::<gtk::Button>("close-window") {
        let dialog_for_close = dialog.clone();
        button.connect_clicked(move |_| {
            dialog_for_close.close();
        });
    }

    let carousel_for_left = carousel.clone();
    let pages_for_left = pages.clone();
    left_button.connect_clicked(move |_| {
        let index = carousel_for_left.position() as isize - 1;
        let index = index.max(0) as usize;
        if let Some(page) = pages_for_left.get(index) {
            carousel_for_left.scroll_to(page, true);
        }
    });

    let carousel_for_right = carousel.clone();
    let pages_for_right = pages.clone();
    right_button.connect_clicked(move |_| {
        let index = carousel_for_right.position() as usize + 1;
        if let Some(page) = pages_for_right.get(index.min(pages_for_right.len().saturating_sub(1)))
        {
            carousel_for_right.scroll_to(page, true);
        }
    });

    let left_for_change = left_button.clone();
    let right_for_change = right_button.clone();
    carousel.connect_page_changed(move |carousel, index| {
        left_for_change.set_sensitive(index > 0);
        right_for_change.set_sensitive(index + 1 < carousel.n_pages());
    });

    toolbar.set_content(Some(&overlay));
    dialog.set_child(Some(&toolbar));

    if let Some(parent) = parent {
        dialog.present(Some(parent));
    } else {
        dialog.present(None::<&gtk::Widget>);
    }
}

fn demo_folder() -> PathBuf {
    let folder = glib::user_cache_dir().join(paths::APP_ID).join("demo");
    let destination = folder.join("demo.AppImage");

    if !destination.is_file() {
        let _ = std::fs::create_dir_all(&folder);
        let _ = std::fs::write(
            &destination,
            include_bytes!("../../resources/assets/demo.AppImage"),
        );
    }

    folder
}
