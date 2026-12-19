//! Preferences window.

use crate::app::App;
use crate::integration;
use crate::widgets::*;
use gtk::gio::prelude::*;
use gtk::glib;
use gtk::prelude::*;
use std::rc::Rc;

const INTERVALS: [u32; 5] = [1, 5, 15, 30, 60];

fn row(title: &str, subtitle: Option<&str>, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let r = hbox(12);
    r.set_margin_start(12);
    r.set_margin_end(12);
    r.set_margin_top(10);
    r.set_margin_bottom(10);
    let t = vbox(2);
    t.set_hexpand(true);
    t.append(&label(title, &[]));
    if let Some(s) = subtitle {
        t.append(&small_dim(s));
    }
    r.append(&t);
    control.set_valign(gtk::Align::Center);
    r.append(control);
    r
}

pub fn show(app: &Rc<App>) {
    let win = gtk::Window::builder()
        .transient_for(app.window())
        .modal(true)
        .title("Preferenze")
        .default_width(520)
        .resizable(false)
        .build();
    let header = gtk::HeaderBar::new();
    header.add_css_class("flat");
    header.set_title_widget(Some(&label("Preferenze", &["title-4"])));
    win.set_titlebar(Some(&header));

    let content = vbox(10);
    content.set_margin_start(24);
    content.set_margin_end(24);
    content.set_margin_bottom(24);

    // ---- sync
    content.append(&granite::HeaderLabel::new("Sincronizzazione"));
    let list = card_list();
    let labels: Vec<String> = INTERVALS
        .iter()
        .map(|m| {
            if *m == 1 {
                "1 minuto".to_string()
            } else {
                format!("{m} minuti")
            }
        })
        .collect();
    let labels_ref: Vec<&str> = labels.iter().map(String::as_str).collect();
    let interval = gtk::DropDown::from_strings(&labels_ref);
    let cur = app.config.borrow().interval_minutes;
    interval.set_selected(INTERVALS.iter().position(|m| *m == cur).unwrap_or(1) as u32);
    interval.update_property(&[gtk::accessible::Property::Label(
        "Controlla le modifiche ogni",
    )]);
    interval.connect_selected_notify(glib::clone!(
        #[weak]
        app,
        move |d| {
            let m = INTERVALS[(d.selected() as usize).min(INTERVALS.len() - 1)];
            app.apply_config(|c| c.interval_minutes = m, None);
        }
    ));
    list.append(&row("Controlla le modifiche ogni", None, &interval));
    let autostart = gtk::Switch::builder()
        .active(integration::autostart_enabled())
        .build();
    autostart.update_property(&[gtk::accessible::Property::Label("Avvia all'accesso")]);
    autostart.connect_state_set(|_, on| {
        integration::set_autostart(on);
        glib::Propagation::Proceed
    });
    list.append(&row(
        "Avvia all'accesso",
        Some("Sincronizza anche quando la finestra è chiusa."),
        &autostart,
    ));
    content.append(&list);

    // ---- File
    content.append(&granite::HeaderLabel::new("Barra laterale di File"));
    let list = card_list();
    match integration::files_settings() {
        Some(settings) => {
            let net = gtk::Switch::new();
            net.update_property(&[gtk::accessible::Property::Label("Mostra Rete")]);
            settings
                .bind(integration::KEY_SHOW_NETWORK, &net, "active")
                .build();
            list.append(&row(
                "Mostra Rete",
                Some("Mostra la sezione Rete, con “Rete locale” e “Connetti server”."),
                &net,
            ));
            let info = small_dim("La sezione “Drive” con l'albero delle cartelle è attiva.");
            info.set_margin_start(12);
            info.set_margin_end(12);
            info.set_margin_top(6);
            info.set_margin_bottom(10);
            list.append(&info);
        }
        None => {
            let b = vbox(4);
            b.set_margin_start(12);
            b.set_margin_end(12);
            b.set_margin_top(10);
            b.set_margin_bottom(10);
            b.append(&label(
                "La sezione “Drive” non è installata in File",
                &["ed-row-title"],
            ));
            b.append(&small_dim(
                "Installa il pacchetto facoltativo “File con la sezione Drive” per avere l'albero delle cartelle nella barra laterale, gli emblemi sui file e l'interruttore “Mostra Rete”. Se lo avevi già installato, un aggiornamento di elementary OS ha rimesso il File originale: reinstalla il pacchetto.",
            ));
            list.append(&b);
        }
    }
    content.append(&list);

    // ---- account
    content.append(&granite::HeaderLabel::new("Account"));
    let list = card_list();
    let address = app
        .config
        .borrow()
        .account
        .as_ref()
        .map(|a| a.address())
        .unwrap_or_default();
    let out = destructive("Scollega…");
    out.set_action_name(Some("app.sign-out"));
    list.append(&row("Nextcloud", Some(&address), &out));
    content.append(&list);

    win.set_child(Some(&content));
    win.present();
}
