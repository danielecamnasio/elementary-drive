//! First run: connect a Nextcloud account (Login Flow v2 in the browser, or
//! user name + app password), then pick the first folder.

use crate::app::App;
use crate::config::{self, Account, Folder};
use crate::nextcloud::{self, Client, Credentials};
use crate::widgets::*;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

pub struct LoginView {
    pub widget: gtk::Box,
    stack: gtk::Stack,
    server: gtk::Entry,
    browser_button: gtk::Button,
    manual_toggle: gtk::Button,
    manual_box: gtk::Box,
    user: gtk::Entry,
    password: gtk::PasswordEntry,
    manual_button: gtk::Button,
    error: gtk::Label,
    wait_text: gtk::Label,
    wait_cancel: gtk::Button,
    wait_reopen: gtk::Button,
    done_title: gtk::Label,
    autostart: gtk::CheckButton,
    use_drive: gtk::Button,
    choose: gtk::Button,
    later: gtk::Button,
    cancelled: Rc<Cell<bool>>,
    login_url: Rc<std::cell::RefCell<String>>,
}

fn centered(child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = vbox(0);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    b.set_vexpand(true);
    b.append(child);
    b
}

impl LoginView {
    pub fn new() -> Self {
        // ---- step 1: server address
        let form = vbox(10);
        form.set_size_request(420, -1);
        let icon = app_icon(128);
        icon.set_halign(gtk::Align::Center);
        form.append(&icon);
        let title = label("Benvenuto in Elementary Drive", &["title-1"]);
        title.set_halign(gtk::Align::Center);
        title.set_justify(gtk::Justification::Center);
        form.append(&title);
        let sub = dim(&format!(
            "Tieni le tue cartelle sincronizzate con Nextcloud, direttamente da {}.",
            match crate::desktop::FileManager::detect() {
                crate::desktop::FileManager::Other => "il tuo file manager",
                fm => fm.name(),
            }
        ));
        sub.set_justify(gtk::Justification::Center);
        sub.set_halign(gtk::Align::Center);
        form.append(&sub);

        let server_label = label("Indirizzo del server", &["ed-field-label"]);
        server_label.set_margin_top(18);
        let server = gtk::Entry::builder()
            .placeholder_text("https://cloud.esempio.it")
            .input_purpose(gtk::InputPurpose::Url)
            .activates_default(true)
            .build();
        server_label.set_mnemonic_widget(Some(&server));
        form.append(&server_label);
        form.append(&server);
        form.append(&small_dim(
            "Lo stesso indirizzo che usi per aprire Nextcloud nel browser.",
        ));

        let browser_button = suggested("Accedi con il browser");
        browser_button.set_margin_top(8);
        form.append(&browser_button);

        let manual_toggle = gtk::Button::with_label("oppure usa nome utente e password per le app");
        manual_toggle.add_css_class("flat");
        manual_toggle.add_css_class("ed-link");
        form.append(&manual_toggle);

        let manual_box = vbox(8);
        manual_box.set_visible(false);
        let user = gtk::Entry::builder()
            .placeholder_text("Nome utente")
            .build();
        user.update_property(&[gtk::accessible::Property::Label("Nome utente")]);
        let password = gtk::PasswordEntry::builder()
            .placeholder_text("Password per le app")
            .show_peek_icon(true)
            .activates_default(true)
            .build();
        password.update_property(&[gtk::accessible::Property::Label("Password per le app")]);
        let manual_button = suggested("Accedi");
        manual_box.append(&user);
        manual_box.append(&password);
        manual_box.append(&small_dim(
            "Crea una password per le app in Nextcloud: Impostazioni personali › Sicurezza.",
        ));
        manual_box.append(&manual_button);
        form.append(&manual_box);

        let error = label("", &["error"]);
        error.set_visible(false);
        error.set_justify(gtk::Justification::Center);
        error.set_halign(gtk::Align::Center);
        form.append(&error);

        // ---- step 2: waiting for the browser
        let wait = vbox(14);
        wait.set_size_request(420, -1);
        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .width_request(44)
            .height_request(44)
            .build();
        spinner.set_halign(gtk::Align::Center);
        wait.append(&spinner);
        let wt = label("Completa l'accesso nel browser", &["title-2"]);
        wt.set_halign(gtk::Align::Center);
        wait.append(&wt);
        let wait_text = dim("");
        wait_text.set_justify(gtk::Justification::Center);
        wait_text.set_halign(gtk::Align::Center);
        wait.append(&wait_text);
        let wb = hbox(8);
        wb.set_halign(gtk::Align::Center);
        let wait_cancel = button("Annulla");
        let wait_reopen = button("Riapri la pagina");
        wb.append(&wait_cancel);
        wb.append(&wait_reopen);
        wait.append(&wb);

        // ---- step 3: connected
        let done = vbox(12);
        done.set_size_request(460, -1);
        let done_icon = gtk::Overlay::new();
        done_icon.set_child(Some(&app_icon(96)));
        let check = gtk::Image::from_icon_name("process-completed");
        check.set_pixel_size(32);
        check.set_halign(gtk::Align::End);
        check.set_valign(gtk::Align::End);
        done_icon.add_overlay(&check);
        done_icon.set_halign(gtk::Align::Center);
        done.append(&done_icon);
        let done_title = label("", &["title-2"]);
        done_title.set_halign(gtk::Align::Center);
        done.append(&done_title);
        let ds = dim("Scegli cosa sincronizzare. Puoi aggiungere altre cartelle quando vuoi.");
        ds.set_justify(gtk::Justification::Center);
        ds.set_halign(gtk::Align::Center);
        done.append(&ds);
        let autostart = gtk::CheckButton::with_label("Avvia Elementary Drive all'accesso");
        autostart.set_active(true);
        autostart.set_halign(gtk::Align::Center);
        done.append(&autostart);
        let use_drive = suggested("Sincronizza tutto in ~/Drive");
        use_drive.set_margin_top(8);
        done.append(&use_drive);
        let db = hbox(8);
        db.set_homogeneous(true);
        let later = button("Più tardi");
        let choose = button("Scegli cartella…");
        db.append(&later);
        db.append(&choose);
        done.append(&db);

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .build();
        stack.add_named(&centered(&form), Some("form"));
        stack.add_named(&centered(&wait), Some("wait"));
        stack.add_named(&centered(&done), Some("done"));

        let widget = vbox(0);
        widget.add_css_class("ed-welcome");
        widget.append(&stack);
        stack.set_vexpand(true);
        let foot = small_dim("Elementary Drive non salva la tua password: l'accesso resta nel portachiavi di sistema.");
        foot.set_halign(gtk::Align::Center);
        foot.set_margin_bottom(16);
        foot.set_margin_top(8);
        widget.append(&foot);

        Self {
            widget,
            stack,
            server,
            browser_button,
            manual_toggle,
            manual_box,
            user,
            password,
            manual_button,
            error,
            wait_text,
            wait_cancel,
            wait_reopen,
            done_title,
            autostart,
            use_drive,
            choose,
            later,
            cancelled: Rc::new(Cell::new(false)),
            login_url: Default::default(),
        }
    }

    pub fn reset(&self) {
        self.stack.set_visible_child_name("form");
        self.error.set_visible(false);
        self.password.set_text("");
        self.set_busy(false);
    }

    /// The saved password no longer works: ask to log in again.
    pub fn show_reauth(&self, server: &str) {
        self.reset();
        self.server.set_text(server);
        self.error
            .set_label("L'accesso a Nextcloud è scaduto o è stato revocato. Accedi di nuovo.");
        self.error.set_visible(true);
    }

    fn set_busy(&self, busy: bool) {
        self.browser_button.set_sensitive(!busy);
        self.manual_button.set_sensitive(!busy);
        self.server.set_sensitive(!busy);
    }

    fn show_error(&self, text: &str) {
        self.error.set_label(text);
        self.error.set_visible(true);
        self.set_busy(false);
        self.stack.set_visible_child_name("form");
    }
}

pub fn connect(app: &Rc<App>) {
    let v = &app.ui_login();
    v.manual_toggle.connect_clicked(glib::clone!(
        #[weak(rename_to = mb)]
        v.manual_box,
        move |_| mb.set_visible(!mb.is_visible())
    ));

    v.browser_button.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| start_browser_login(&app)
    ));
    v.server.connect_activate(glib::clone!(
        #[weak]
        app,
        move |_| start_browser_login(&app)
    ));
    v.wait_cancel.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| {
            let v = app.ui_login();
            v.cancelled.set(true);
            v.reset();
        }
    ));
    v.wait_reopen.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| open_uri(&app.ui_login().login_url.borrow())
    ));
    let manual = glib::clone!(
        #[weak]
        app,
        move || {
            let v = app.ui_login();
            let server = nextcloud::normalize_server(&v.server.text());
            let creds = Credentials {
                server,
                login_name: v.user.text().trim().to_string(),
                app_password: v.password.text().to_string(),
            };
            if creds.login_name.is_empty() || creds.app_password.is_empty() {
                v.show_error("Inserisci nome utente e password per le app.");
                return;
            }
            v.set_busy(true);
            finish_login(&app, creds);
        }
    );
    let m2 = manual.clone();
    v.manual_button.connect_clicked(move |_| manual());
    v.password.connect_activate(move |_| m2());

    v.use_drive.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| {
            let local = glib::home_dir().join("Drive");
            if let Err(e) = std::fs::create_dir_all(&local) {
                error(
                    app.window(),
                    "Impossibile creare la cartella ~/Drive",
                    &e.to_string(),
                );
                return;
            }
            let id = app.config.borrow().new_folder_id();
            app.add_folder(Folder {
                id,
                name: "Drive".into(),
                local,
                remote: String::new(),
                enabled: true,
                skip_hidden: true,
            });
            finish_setup(&app);
        }
    ));
    v.choose.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| {
            finish_setup(&app);
            crate::ui_folder::add_folder_dialog(&app, None);
        }
    ));
    v.later.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| finish_setup(&app)
    ));
}

fn finish_setup(app: &Rc<App>) {
    crate::desktop::set_autostart(app.ui_login().autostart.is_active());
    app.show_main();
}

fn start_browser_login(app: &Rc<App>) {
    let v = app.ui_login();
    let text = v.server.text().to_string();
    if text.trim().is_empty() {
        v.show_error("Scrivi l'indirizzo del tuo Nextcloud.");
        return;
    }
    let server = nextcloud::normalize_server(&text);
    v.error.set_visible(false);
    v.set_busy(true);
    v.cancelled.set(false);
    let cancelled = v.cancelled.clone();
    glib::spawn_future_local(glib::clone!(
        #[weak]
        app,
        async move {
            let s = server.clone();
            let flow = gio::spawn_blocking(move || nextcloud::login_flow_start(&s)).await;
            let flow = match flow {
                Ok(Ok(f)) => f,
                Ok(Err(e)) => {
                    app.ui_login()
                        .show_error(&format!("Impossibile contattare {server}. {e}"));
                    return;
                }
                Err(_) => return,
            };
            let v = app.ui_login();
            *v.login_url.borrow_mut() = flow.login.clone();
            let host = url::Url::parse(&server)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or(server.clone());
            v.wait_text.set_label(&format!(
                "Si è aperta la pagina di accesso di {host}. Conferma “Concedi accesso” e torna qui: il collegamento si completa da solo."
            ));
            v.stack.set_visible_child_name("wait");
            open_uri(&flow.login);

            // Poll for up to 20 minutes.
            for _ in 0..600 {
                glib::timeout_future_seconds(2).await;
                if cancelled.get() {
                    return;
                }
                let poll = flow.poll.clone();
                match gio::spawn_blocking(move || nextcloud::login_flow_poll(&poll)).await {
                    Ok(Ok(Some(creds))) => {
                        finish_login(&app, creds);
                        return;
                    }
                    Ok(Ok(None)) => continue,
                    Ok(Err(e)) => {
                        app.ui_login().show_error(&e.0);
                        return;
                    }
                    Err(_) => return,
                }
            }
            app.ui_login()
                .show_error("Tempo scaduto: riprova ad accedere.");
        }
    ));
}

fn finish_login(app: &Rc<App>, creds: Credentials) {
    glib::spawn_future_local(glib::clone!(
        #[weak]
        app,
        async move {
            let c = creds.clone();
            let info = gio::spawn_blocking(move || {
                let client = Client::new(&c.server, &c.login_name, &c.app_password, &c.login_name);
                client.user_info()
            })
            .await;
            let info = match info {
                Ok(Ok(i)) => i,
                Ok(Err(e)) => {
                    app.ui_login()
                        .show_error(&format!("Accesso non riuscito. {e}"));
                    return;
                }
                Err(_) => return,
            };
            let account = Account {
                server: nextcloud::normalize_server(&creds.server),
                login_name: creds.login_name.clone(),
                user_id: info.id,
                display_name: info.display_name,
                email: info.email,
            };
            if let Err(e) = config::store_password(&account, &creds.app_password) {
                app.ui_login().show_error(&format!(
                    "Impossibile salvare l'accesso nel portachiavi: {e}"
                ));
                return;
            }
            let had_folders = !app.config.borrow().folders.is_empty();
            app.apply_config(
                |c| c.account = Some(account.clone()),
                Some(creds.app_password.clone()),
            );
            let v = app.ui_login();
            v.set_busy(false);
            if had_folders {
                // Logging in again after an expired password.
                app.show_main();
                app.sync_now(None);
            } else {
                v.done_title
                    .set_label(&format!("Collegato a {}", account.host()));
                v.stack.set_visible_child_name("done");
            }
        }
    ));
}
