//! Drive: a light Nextcloud client for elementary OS.
#![allow(clippy::type_complexity, clippy::enum_variant_names)]

mod app;
mod config;
mod desktop;
mod integration;
mod nextcloud;
mod sync;
mod ui_folder;
mod ui_login;
mod ui_prefs;
mod widgets;
mod worker;

use granite::prelude::SettingsExt as _;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

const CSS: &str = include_str!("style.css");

fn main() -> glib::ExitCode {
    desktop::migrate_old_names();
    let gtk_app = gtk::Application::builder()
        .application_id(config::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    gtk_app.add_main_option(
        "background",
        glib::Char::from(b'b'),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Avvia senza aprire la finestra",
        None,
    );

    let state: std::rc::Rc<std::cell::RefCell<Option<std::rc::Rc<app::App>>>> = Default::default();

    gtk_app.connect_startup(glib::clone!(
        #[strong]
        state,
        move |gtk_app| {
            granite::init();
            // Follow the light/dark preference from System Settings.
            let granite_settings = granite::Settings::default();
            let gtk_settings = gtk::Settings::default().unwrap();
            gtk_settings.set_gtk_application_prefer_dark_theme(
                granite_settings.prefers_color_scheme() == granite::SettingsColorScheme::Dark,
            );
            granite_settings.connect_prefers_color_scheme_notify(move |s| {
                gtk_settings.set_gtk_application_prefer_dark_theme(
                    s.prefers_color_scheme() == granite::SettingsColorScheme::Dark,
                );
            });

            let provider = gtk::CssProvider::new();
            provider.load_from_string(CSS);
            gtk::style_context_add_provider_for_display(
                &gtk::gdk::Display::default().unwrap(),
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );

            // Keep running in the background after the window is closed.
            let hold = gtk_app.hold();
            std::mem::forget(hold);

            *state.borrow_mut() = Some(app::App::new(gtk_app));
        }
    ));

    gtk_app.connect_command_line(glib::clone!(
        #[strong]
        state,
        move |gtk_app, cmd| {
            let background = cmd.options_dict().contains("background");
            if let Some(app) = state.borrow().as_ref() {
                if !background {
                    app.present();
                }
            } else {
                gtk_app.activate();
            }
            glib::ExitCode::SUCCESS
        }
    ));

    gtk_app.connect_activate(glib::clone!(
        #[strong]
        state,
        move |_| {
            if let Some(app) = state.borrow().as_ref() {
                app.present();
            }
        }
    ));

    gtk_app.connect_shutdown(glib::clone!(
        #[strong]
        state,
        move |_| {
            if let Some(app) = state.borrow_mut().take() {
                app.shutdown();
            }
        }
    ));

    gtk_app.run()
}
