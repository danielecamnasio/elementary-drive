//! Small helpers to build widgets in the elementary style.

use gtk::prelude::*;

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

pub fn dim(text: &str) -> gtk::Label {
    label(text, &["dim-label"])
}

pub fn small_dim(text: &str) -> gtk::Label {
    label(text, &["dim-label", "small-label"])
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn button(text: &str) -> gtk::Button {
    gtk::Button::with_label(text)
}

pub fn suggested(text: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("suggested-action");
    b
}

pub fn destructive(text: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("destructive-action");
    b
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    b
}

pub fn flat_icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = icon_button(icon, tooltip);
    b.add_css_class("flat");
    b
}

/// A list with rounded corners on a white card, like the mockup.
pub fn card_list() -> gtk::ListBox {
    let l = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    l.add_css_class("card");
    l.add_css_class("rich-list");
    l.add_css_class("ed-card-list");
    l
}

pub fn clear_list(list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

pub fn clear_box(b: &gtk::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{:.1} {}", v, UNITS[i]).replace('.', ",")
    }
}

/// "ora", "2 min fa", "ieri alle 18:40"…
pub fn relative_time(unix: i64) -> String {
    let now = crate::nextcloud::now();
    let diff = now - unix;
    if diff < 60 {
        return "ora".into();
    }
    if diff < 3600 {
        return format!("{} min fa", diff / 60);
    }
    let dt = gtk::glib::DateTime::from_unix_local(unix).ok();
    let today = gtk::glib::DateTime::now_local().ok();
    match (dt, today) {
        (Some(dt), Some(today)) => {
            let time = dt
                .format("%H:%M")
                .map(|s| s.to_string())
                .unwrap_or_default();
            if dt.ymd() == today.ymd() {
                format!("oggi alle {time}")
            } else if today
                .add_days(-1)
                .map(|y| y.ymd() == dt.ymd())
                .unwrap_or(false)
            {
                format!("ieri alle {time}")
            } else {
                dt.format("%d/%m/%Y %H:%M")
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            }
        }
        _ => String::new(),
    }
}

/// Ask a yes/no question with a Granite message dialog.
// Granite.MessageDialog is still a GtkDialog subclass in Granite 7.
#[allow(deprecated)]
pub fn confirm(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    body: &str,
    action: &str,
    destructive_action: bool,
    on_yes: impl Fn() + 'static,
) {
    let dialog = granite::MessageDialog::with_image_from_icon_name(
        title,
        body,
        if destructive_action {
            "dialog-warning"
        } else {
            "dialog-question"
        },
        gtk::ButtonsType::None,
    );
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.add_button("Annulla", gtk::ResponseType::Cancel);
    let btn = dialog.add_button(action, gtk::ResponseType::Accept);
    btn.add_css_class(if destructive_action {
        "destructive-action"
    } else {
        "suggested-action"
    });
    dialog.connect_response(move |d, resp| {
        if resp == gtk::ResponseType::Accept {
            on_yes();
        }
        d.destroy();
    });
    dialog.present();
}

/// Show an error with a Granite message dialog.
#[allow(deprecated)]
pub fn error(parent: &impl IsA<gtk::Window>, title: &str, body: &str) {
    let dialog = granite::MessageDialog::with_image_from_icon_name(
        title,
        body,
        "dialog-error",
        gtk::ButtonsType::Close,
    );
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.connect_response(|d, _| d.destroy());
    dialog.present();
}

pub fn open_uri(uri: &str) {
    let _ = gtk::gio::AppInfo::launch_default_for_uri(uri, gtk::gio::AppLaunchContext::NONE);
}

pub fn open_path(path: &std::path::Path) {
    let uri = gtk::gio::File::for_path(path).uri();
    open_uri(&uri);
}

pub fn folder_icon(size: i32) -> gtk::Image {
    let img = gtk::Image::from_icon_name("folder");
    img.set_pixel_size(size);
    img
}

pub fn app_icon(size: i32) -> gtk::Image {
    let img = gtk::Image::from_icon_name(crate::config::APP_ID);
    img.set_pixel_size(size);
    img
}
