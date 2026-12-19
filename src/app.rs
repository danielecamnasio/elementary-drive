//! The application controller and the main window.

use crate::config::{self, Config, Folder};
use crate::integration::{self, SidebarState};
use crate::nextcloud::{Client, Quota};
use crate::sync::{self, ActivityKind, Conflict, Resolution, SharedStatus};
use crate::widgets::*;
use crate::worker::{Command, Event, FolderState, Worker};
use crate::{ui_folder, ui_login, ui_prefs};
use granite::prelude::*;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;

pub struct Activity {
    pub text: String,
    pub kind: ActivityKind,
    pub when: i64,
}

struct FolderRow {
    status_icon: gtk::Image,
    status_label: gtk::Label,
    progress: gtk::ProgressBar,
    action: gtk::Button,
}

pub struct Ui {
    pub window: gtk::ApplicationWindow,
    root: gtk::Stack,
    pages: gtk::Stack,
    nav: gtk::ListBox,
    account_name: gtk::Label,
    account_address: gtk::Label,
    quota_label: gtk::Label,
    quota_bar: gtk::LevelBar,
    folders_badge: gtk::Label,
    conflicts_badge: gtk::Label,
    // status card
    status_icon: gtk::Image,
    status_title: gtk::Label,
    status_sub: gtk::Label,
    status_button: gtk::Button,
    folder_list: gtk::ListBox,
    recent_box: gtk::Box,
    activity_list: gtk::ListBox,
    conflict_list: gtk::Box,
    detail: gtk::Box,
    pause_button: gtk::Button,
    sync_button: gtk::Button,
    login: ui_login::LoginView,
}

pub struct App {
    pub gtk_app: gtk::Application,
    pub config: RefCell<Config>,
    pub status: SharedStatus,
    worker: Worker,
    pub ui: Ui,
    rows: RefCell<HashMap<String, FolderRow>>,
    states: RefCell<HashMap<String, FolderState>>,
    pub conflicts: RefCell<HashMap<String, Vec<Conflict>>>,
    pub activity: RefCell<VecDeque<Activity>>,
    quota: RefCell<Option<Quota>>,
    detail_folder: RefCell<Option<String>>,
    dbus_id: RefCell<Option<gio::RegistrationId>>,
    pub client: RefCell<Option<Client>>,
    started: Cell<bool>,
}

impl App {
    pub fn new(gtk_app: &gtk::Application) -> Rc<Self> {
        let status: SharedStatus = Default::default();
        let (worker, events) = Worker::start(status.clone());
        let config = Config::load();

        let app = Rc::new(App {
            gtk_app: gtk_app.clone(),
            config: RefCell::new(config),
            status,
            worker,
            ui: build_ui(gtk_app),
            rows: Default::default(),
            states: Default::default(),
            conflicts: Default::default(),
            activity: Default::default(),
            quota: Default::default(),
            detail_folder: Default::default(),
            dbus_id: Default::default(),
            client: Default::default(),
            started: Cell::new(false),
        });

        app.connect_ui();
        app.setup_actions();
        ui_login::connect(&app);

        // Events from the sync thread.
        glib::spawn_future_local(glib::clone!(
            #[weak]
            app,
            async move {
                while let Ok(ev) = events.recv().await {
                    app.on_event(ev);
                }
            }
        ));

        crate::desktop::install_user_integration();
        // D-Bus interface used by the plugin of File and the extension of Nemo.
        if let Some(conn) = gtk_app.dbus_connection() {
            *app.dbus_id.borrow_mut() = integration::register(&conn, app.clone());
        }

        app.start();
        app
    }

    /// Load credentials and hand everything to the sync thread.
    fn start(self: &Rc<Self>) {
        let cfg = self.config.borrow().clone();
        match &cfg.account {
            Some(acc) => {
                let pw = config::lookup_password(acc);
                if let Some(pw) = &pw {
                    *self.client.borrow_mut() =
                        Some(Client::new(&acc.server, &acc.login_name, pw, &acc.user_id));
                }
                self.worker.send(Command::Config(cfg.clone(), pw.clone()));
                if pw.is_none() {
                    self.ui.login.show_reauth(&acc.server);
                    self.ui.root.set_visible_child_name("welcome");
                } else {
                    self.ui.root.set_visible_child_name("main");
                }
            }
            None => self.ui.root.set_visible_child_name("welcome"),
        }
        self.started.set(true);
        self.refresh_all();
    }

    pub fn present(&self) {
        self.ui.window.present();
    }

    pub fn shutdown(&self) {
        self.worker.cancel.store(true, Ordering::Relaxed);
        self.worker.send(Command::Quit);
        integration::write_sidebar(&self.config.borrow(), SidebarState::Paused);
    }

    pub fn ui_login(&self) -> &ui_login::LoginView {
        &self.ui.login
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.ui.window
    }

    // ------------------------------------------------------------ settings

    /// Save the settings and pass them on to the sync thread.
    pub fn apply_config(self: &Rc<Self>, f: impl FnOnce(&mut Config), password: Option<String>) {
        f(&mut self.config.borrow_mut());
        let cfg = self.config.borrow().clone();
        cfg.save();
        if let (Some(acc), Some(pw)) = (&cfg.account, &password) {
            *self.client.borrow_mut() =
                Some(Client::new(&acc.server, &acc.login_name, pw, &acc.user_id));
        }
        self.worker.cancel.store(true, Ordering::Relaxed);
        self.worker.send(Command::Config(cfg, password));
        self.refresh_all();
    }

    pub fn sync_now(&self, folder: Option<String>) {
        self.worker.send(Command::SyncNow(folder));
    }

    pub fn resolve(&self, folder: &str, rel: &str, how: Resolution) {
        self.worker.send(Command::Resolve {
            folder: folder.into(),
            rel: rel.into(),
            how,
        });
    }

    pub fn set_paused(self: &Rc<Self>, paused: bool) {
        self.apply_config(|c| c.paused = paused, None);
        if !paused {
            self.sync_now(None);
        }
    }

    pub fn add_folder(self: &Rc<Self>, folder: Folder) {
        let id = folder.id.clone();
        self.apply_config(|c| c.folders.push(folder), None);
        self.sync_now(Some(id));
    }

    pub fn remove_folder(self: &Rc<Self>, id: &str) {
        let local = self
            .config
            .borrow()
            .folders
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.local.clone());
        self.apply_config(|c| c.folders.retain(|f| f.id != id), None);
        sync::delete_state(id);
        if let Some(local) = local {
            self.status.write().unwrap().clear_under(&local);
        }
        self.conflicts.borrow_mut().remove(id);
        self.states.borrow_mut().remove(id);
        self.show_page("folders");
        self.refresh_all();
    }

    pub fn sign_out(self: &Rc<Self>) {
        let acc = self.config.borrow().account.clone();
        if let Some(acc) = acc {
            config::clear_password(&acc);
        }
        for f in self.config.borrow().folders.iter() {
            sync::delete_state(&f.id);
        }
        *self.client.borrow_mut() = None;
        self.apply_config(
            |c| {
                c.account = None;
                c.folders.clear();
            },
            None,
        );
        self.conflicts.borrow_mut().clear();
        self.states.borrow_mut().clear();
        self.activity.borrow_mut().clear();
        self.ui.login.reset();
        self.ui.root.set_visible_child_name("welcome");
    }

    pub fn show_main(&self) {
        self.ui.root.set_visible_child_name("main");
    }

    // -------------------------------------------------------------- events

    fn on_event(self: &Rc<Self>, ev: Event) {
        match ev {
            Event::Folder { id, state } => {
                self.states.borrow_mut().insert(id.clone(), state);
                self.update_folder_row(&id);
                self.update_status_card();
            }
            Event::Conflicts { id, list } => {
                let old = self
                    .conflicts
                    .borrow()
                    .get(&id)
                    .map(|l| l.len())
                    .unwrap_or(0);
                if list.len() > old {
                    self.notify_conflict(&list[list.len() - 1].rel);
                }
                self.conflicts.borrow_mut().insert(id.clone(), list);
                self.refresh_conflicts();
                self.update_folder_row(&id);
                if self.detail_folder.borrow().as_deref() == Some(id.as_str()) {
                    self.show_detail(&id);
                }
            }
            Event::Activity { text, kind, when } => {
                let mut act = self.activity.borrow_mut();
                act.push_front(Activity { text, kind, when });
                act.truncate(300);
                drop(act);
                self.refresh_activity();
            }
            Event::Quota(q) => {
                *self.quota.borrow_mut() = Some(q);
                self.update_quota();
            }
            Event::AuthFailed => {
                let server = self
                    .config
                    .borrow()
                    .account
                    .as_ref()
                    .map(|a| a.server.clone());
                if let Some(server) = server {
                    self.ui.login.show_reauth(&server);
                    self.ui.root.set_visible_child_name("welcome");
                }
            }
        }
        self.write_sidebar();
    }

    fn notify_conflict(&self, rel: &str) {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let n = gio::Notification::new(&format!("Conflitto in {name}"));
        n.set_body(Some("Il file è cambiato sia qui che su Nextcloud."));
        n.set_icon(&gio::ThemedIcon::new(config::APP_ID));
        n.add_button("Risolvi", "app.show-conflicts");
        n.set_default_action("app.show-conflicts");
        self.gtk_app.send_notification(Some("conflict"), &n);
    }

    fn overall(&self) -> SidebarState {
        if self.config.borrow().paused {
            return SidebarState::Paused;
        }
        let states = self.states.borrow();
        if states
            .values()
            .any(|s| matches!(s, FolderState::Syncing { .. }))
        {
            SidebarState::Syncing
        } else if states.values().any(|s| matches!(s, FolderState::Error(_)))
            || self.conflicts.borrow().values().any(|l| !l.is_empty())
        {
            SidebarState::Error
        } else {
            SidebarState::Idle
        }
    }

    fn write_sidebar(&self) {
        integration::write_sidebar(&self.config.borrow(), self.overall());
        crate::desktop::sync_bookmarks(&self.config.borrow());
    }

    // ---------------------------------------------------------------- views

    fn refresh_all(self: &Rc<Self>) {
        if !self.started.get() {
            return;
        }
        let cfg = self.config.borrow().clone();
        if let Some(acc) = &cfg.account {
            self.ui.account_name.set_label(&acc.display_name);
            self.ui.account_address.set_label(&acc.address());
        }
        let pause_icon = if cfg.paused {
            "media-playback-start-symbolic"
        } else {
            "media-playback-pause-symbolic"
        };
        if crate::desktop::xapp_look() {
            self.ui.pause_button.set_child(Some(&labelled_icon(
                pause_icon,
                if cfg.paused {
                    "Riprendi"
                } else {
                    "Metti in pausa"
                },
            )));
        } else {
            self.ui.pause_button.set_icon_name(pause_icon);
        }
        self.ui.pause_button.set_tooltip_text(Some(if cfg.paused {
            "Riprendi la sincronizzazione"
        } else {
            "Metti in pausa"
        }));
        self.rebuild_folder_list();
        self.refresh_conflicts();
        self.refresh_activity();
        self.update_status_card();
        self.update_quota();
        self.write_sidebar();
        if let Some(id) = self.detail_folder.borrow().clone() {
            if cfg.folders.iter().any(|f| f.id == id)
                && self.ui.pages.visible_child_name().as_deref() == Some("detail")
            {
                self.show_detail(&id);
            }
        }
    }

    pub fn show_page(&self, name: &str) {
        self.ui.pages.set_visible_child_name(name);
        let index = match name {
            "folders" | "detail" => 0,
            "activity" => 1,
            "conflicts" => 2,
            _ => -1,
        };
        if index >= 0 {
            if let Some(row) = self.ui.nav.row_at_index(index) {
                self.ui.nav.select_row(Some(&row));
            }
        }
    }

    fn rebuild_folder_list(self: &Rc<Self>) {
        let list = &self.ui.folder_list;
        clear_list(list);
        self.rows.borrow_mut().clear();
        let folders = self.config.borrow().folders.clone();
        self.ui.folders_badge.set_label(&folders.len().to_string());
        if folders.is_empty() {
            let ph = granite::Placeholder::new("Nessuna cartella sincronizzata");
            ph.set_description("Aggiungi una cartella per tenerla allineata con il tuo Nextcloud.");
            ph.set_icon(&gio::ThemedIcon::new("folder-remote"));
            list.append(&ph);
            return;
        }
        for f in folders {
            let row = hbox(14);
            row.set_margin_top(10);
            row.set_margin_bottom(10);
            row.set_margin_start(12);
            row.set_margin_end(8);
            row.append(&folder_icon(32));

            let text = vbox(2);
            text.set_hexpand(true);
            text.set_valign(gtk::Align::Center);
            let title = label(&f.name, &["ed-row-title"]);
            let sub = small_dim(&format!(
                "{} ⇄ {}",
                config::fmt_home(&f.local),
                f.remote_display()
            ));
            sub.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            let progress = gtk::ProgressBar::builder()
                .visible(false)
                .margin_top(6)
                .build();
            progress.set_size_request(240, -1);
            progress.set_halign(gtk::Align::Start);
            text.append(&title);
            text.append(&sub);
            text.append(&progress);
            row.append(&text);

            let status = hbox(6);
            status.set_valign(gtk::Align::Center);
            let status_icon = gtk::Image::new();
            let status_label = label("", &["small-label"]);
            status_label.set_wrap(false);
            status.append(&status_icon);
            status.append(&status_label);
            row.append(&status);

            let action = button(&crate::desktop::FileManager::detect().open_label());
            action.set_valign(gtk::Align::Center);
            row.append(&action);
            let more = flat_icon_button(
                "view-more-symbolic",
                &format!("Altre azioni per {}", f.name),
            );
            more.set_valign(gtk::Align::Center);
            row.append(&more);

            let id = f.id.clone();
            action.connect_clicked(glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[strong]
                id,
                move |_| {
                    let has_conflicts = app
                        .conflicts
                        .borrow()
                        .get(&id)
                        .is_some_and(|l| !l.is_empty());
                    if has_conflicts {
                        app.show_detail(&id);
                    } else if let Some(f) = app.config.borrow().folders.iter().find(|f| f.id == id)
                    {
                        open_path(&f.local);
                    }
                }
            ));
            more.connect_clicked(glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[strong]
                id,
                move |_| app.show_detail(&id)
            ));

            let lbr = gtk::ListBoxRow::builder()
                .child(&row)
                .activatable(true)
                .build();
            lbr.set_widget_name(&f.id);
            list.append(&lbr);
            self.rows.borrow_mut().insert(
                f.id.clone(),
                FolderRow {
                    status_icon,
                    status_label,
                    progress,
                    action,
                },
            );
            self.update_folder_row(&f.id);
        }
    }

    fn update_folder_row(&self, id: &str) {
        let rows = self.rows.borrow();
        let Some(row) = rows.get(id) else { return };
        let n_conflicts = self
            .conflicts
            .borrow()
            .get(id)
            .map(|l| l.len())
            .unwrap_or(0);
        let paused = self.config.borrow().paused;
        let enabled = self
            .config
            .borrow()
            .folders
            .iter()
            .find(|f| f.id == id)
            .is_some_and(|f| f.enabled);
        let state = self
            .states
            .borrow()
            .get(id)
            .cloned()
            .unwrap_or(FolderState::Waiting);
        row.progress.set_visible(false);
        for c in ["success", "error", "accent"] {
            row.status_label.remove_css_class(c);
        }
        row.action
            .set_label(&crate::desktop::FileManager::detect().open_label());
        let (icon, text, class) = if paused {
            ("media-playback-pause-symbolic", "In pausa".to_string(), "")
        } else if !enabled {
            (
                "media-playback-pause-symbolic",
                "Sincronizzazione disattivata".to_string(),
                "",
            )
        } else if n_conflicts > 0 {
            row.action.set_label("Risolvi…");
            (
                "dialog-warning-symbolic",
                if n_conflicts == 1 {
                    "1 conflitto da risolvere".into()
                } else {
                    format!("{n_conflicts} conflitti da risolvere")
                },
                "error",
            )
        } else {
            match &state {
                FolderState::Waiting => ("content-loading-symbolic", "In attesa…".into(), ""),
                FolderState::Syncing { done, total, .. } => {
                    if *total > 0 {
                        row.progress.set_visible(true);
                        row.progress.set_fraction(*done as f64 / *total as f64);
                        (
                            "emblem-synchronizing-symbolic",
                            format!("{done} di {total}"),
                            "accent",
                        )
                    } else {
                        (
                            "emblem-synchronizing-symbolic",
                            "Controllo modifiche…".into(),
                            "accent",
                        )
                    }
                }
                FolderState::Idle { last_sync } => (
                    "object-select-symbolic",
                    format!("Sincronizzata · {}", relative_time(*last_sync)),
                    "success",
                ),
                FolderState::Error(e) => ("dialog-error-symbolic", e.clone(), "error"),
                FolderState::Paused => ("media-playback-pause-symbolic", "In pausa".into(), ""),
            }
        };
        row.status_icon.set_icon_name(Some(icon));
        row.status_label.set_label(&text);
        row.status_label.set_tooltip_text(Some(&text));
        row.status_label.set_max_width_chars(28);
        row.status_label
            .set_ellipsize(gtk::pango::EllipsizeMode::End);
        if !class.is_empty() {
            row.status_label.add_css_class(class);
        }
    }

    fn update_status_card(&self) {
        let ui = &self.ui;
        let paused = self.config.borrow().paused;
        let states = self.states.borrow();
        let folders = self.config.borrow().folders.clone();
        let n_conflicts: usize = self.conflicts.borrow().values().map(|l| l.len()).sum();
        let syncing = folders.iter().find_map(|f| match states.get(&f.id) {
            Some(FolderState::Syncing {
                done,
                total,
                current,
            }) => Some((f.name.clone(), *done, *total, current.clone())),
            _ => None,
        });
        let errors: Vec<String> = folders
            .iter()
            .filter_map(|f| match states.get(&f.id) {
                Some(FolderState::Error(e)) => Some(format!("{}: {e}", f.name)),
                _ => None,
            })
            .collect();
        let last = folders
            .iter()
            .filter_map(|f| match states.get(&f.id) {
                Some(FolderState::Idle { last_sync }) => Some(*last_sync),
                _ => None,
            })
            .max();
        ui.status_button.set_visible(true);
        let (icon, title, sub, btn): (&str, String, String, &str) = if paused {
            (
                "media-playback-pause-symbolic",
                "Sincronizzazione in pausa".into(),
                "Le modifiche verranno sincronizzate quando riprendi.".into(),
                "Riprendi",
            )
        } else if let Some((name, done, total, current)) = syncing {
            let sub = if total > 0 {
                format!(
                    "{done} di {total} elementi in {name}{}",
                    if current.is_empty() {
                        String::new()
                    } else {
                        format!(" · {current}")
                    }
                )
            } else {
                format!("Controllo delle modifiche in {name}…")
            };
            (
                "emblem-synchronizing-symbolic",
                "Sincronizzazione in corso".into(),
                sub,
                "Metti in pausa",
            )
        } else if !errors.is_empty() {
            (
                "dialog-error-symbolic",
                "Sincronizzazione non completata".into(),
                errors.join(" · "),
                "Riprova",
            )
        } else if n_conflicts > 0 {
            (
                "dialog-warning-symbolic",
                if n_conflicts == 1 {
                    "1 conflitto da risolvere".into()
                } else {
                    format!("{n_conflicts} conflitti da risolvere")
                },
                "Alcuni file sono cambiati sia qui che su Nextcloud.".into(),
                "Risolvi…",
            )
        } else if folders.is_empty() {
            (
                "folder-new-symbolic",
                "Pronto".into(),
                "Aggiungi una cartella per iniziare.".into(),
                "",
            )
        } else {
            (
                "object-select-symbolic",
                "Tutto sincronizzato".into(),
                last.map(|t| format!("Ultimo controllo: {}", relative_time(t)))
                    .unwrap_or_else(|| "In attesa del primo controllo…".into()),
                "Sincronizza ora",
            )
        };
        ui.status_icon.set_icon_name(Some(icon));
        for c in ["ed-status-error", "ed-status-warning", "ed-status-ok"] {
            ui.status_icon.remove_css_class(c);
        }
        match icon {
            "dialog-error-symbolic" => ui.status_icon.add_css_class("ed-status-error"),
            "dialog-warning-symbolic" => ui.status_icon.add_css_class("ed-status-warning"),
            "object-select-symbolic" => ui.status_icon.add_css_class("ed-status-ok"),
            _ => {}
        }
        ui.status_title.set_label(&title);
        ui.status_sub.set_label(&sub);
        ui.status_button.set_label(btn);
        ui.status_button.set_visible(!btn.is_empty());
        ui.status_button.set_widget_name(btn);
    }

    fn update_quota(&self) {
        match self.quota.borrow().as_ref() {
            Some(q) => {
                let used = human_size(q.used);
                match q.total {
                    Some(total) if total > 0 => {
                        self.ui
                            .quota_label
                            .set_label(&format!("{used} di {}", human_size(total)));
                        self.ui
                            .quota_bar
                            .set_value((q.used as f64 / total as f64).clamp(0.0, 1.0));
                        self.ui.quota_bar.set_visible(true);
                    }
                    _ => {
                        self.ui.quota_label.set_label(&format!("{used} usati"));
                        self.ui.quota_bar.set_visible(false);
                    }
                }
            }
            None => self.ui.quota_label.set_label("—"),
        }
    }

    fn activity_row(a: &Activity) -> gtk::Box {
        let row = hbox(10);
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("ed-dot");
        dot.add_css_class(match a.kind {
            ActivityKind::Upload => "ed-dot-blue",
            ActivityKind::Download => "ed-dot-green",
            ActivityKind::Delete => "ed-dot-gray",
            ActivityKind::Conflict | ActivityKind::Error => "ed-dot-red",
        });
        dot.set_valign(gtk::Align::Center);
        let text = label(&a.text, &[]);
        text.set_hexpand(true);
        text.set_wrap(false);
        text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let when = small_dim(&relative_time(a.when));
        when.set_wrap(false);
        row.append(&dot);
        row.append(&text);
        row.append(&when);
        row
    }

    fn refresh_activity(&self) {
        clear_box(&self.ui.recent_box);
        clear_list(&self.ui.activity_list);
        let act = self.activity.borrow();
        if act.is_empty() {
            self.ui.recent_box.append(&dim("Nessuna attività recente."));
            let ph = granite::Placeholder::new("Nessuna attività");
            ph.set_description("Qui vedrai i file caricati, scaricati ed eliminati.");
            self.ui.activity_list.append(&ph);
        }
        for a in act.iter().take(4) {
            self.ui.recent_box.append(&Self::activity_row(a));
        }
        for a in act.iter() {
            let r = Self::activity_row(a);
            r.set_margin_top(8);
            r.set_margin_bottom(8);
            r.set_margin_start(12);
            r.set_margin_end(12);
            self.ui.activity_list.append(&r);
        }
    }

    fn refresh_conflicts(self: &Rc<Self>) {
        let total: usize = self.conflicts.borrow().values().map(|l| l.len()).sum();
        self.ui.conflicts_badge.set_label(&total.to_string());
        self.ui.conflicts_badge.set_visible(total > 0);
        let b = &self.ui.conflict_list;
        clear_box(b);
        if total == 0 {
            let ph = granite::Placeholder::new("Nessun conflitto");
            ph.set_description("Quando un file cambia sia qui che su Nextcloud, lo trovi qui per scegliere quale versione tenere.");
            ph.set_icon(&gio::ThemedIcon::new("object-select"));
            b.append(&ph);
            return;
        }
        let folders = self.config.borrow().folders.clone();
        for f in folders {
            let list = self
                .conflicts
                .borrow()
                .get(&f.id)
                .cloned()
                .unwrap_or_default();
            if list.is_empty() {
                continue;
            }
            b.append(&granite::HeaderLabel::new(&f.name));
            b.append(&ui_folder::conflict_card(self, &f, &list));
        }
    }

    pub fn show_detail(self: &Rc<Self>, id: &str) {
        let Some(folder) = self
            .config
            .borrow()
            .folders
            .iter()
            .find(|f| f.id == id)
            .cloned()
        else {
            return;
        };
        *self.detail_folder.borrow_mut() = Some(id.to_string());
        clear_box(&self.ui.detail);
        let content = ui_folder::detail_page(self, &folder);
        self.ui.detail.append(&content);
        self.show_page("detail");
    }

    // ------------------------------------------------------------- wiring

    fn connect_ui(self: &Rc<Self>) {
        let ui = &self.ui;
        ui.nav.connect_row_activated(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_, row| match row.widget_name().as_str() {
                "folders" => app.ui.pages.set_visible_child_name("folders"),
                "activity" => app.ui.pages.set_visible_child_name("activity"),
                "conflicts" => app.ui.pages.set_visible_child_name("conflicts"),
                _ => {}
            }
        ));
        ui.folder_list.connect_row_activated(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_, row| {
                let id = row.widget_name().to_string();
                if !id.is_empty() {
                    app.show_detail(&id);
                }
            }
        ));
        ui.status_button.connect_clicked(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |b| match b.widget_name().as_str() {
                "Metti in pausa" => app.set_paused(true),
                "Riprendi" => app.set_paused(false),
                "Risolvi…" => app.show_page("conflicts"),
                _ => app.sync_now(None),
            }
        ));
        ui.sync_button.connect_clicked(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| app.sync_now(None)
        ));
        ui.pause_button.connect_clicked(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| {
                let paused = app.config.borrow().paused;
                app.set_paused(!paused);
            }
        ));
        ui.window.connect_close_request(|w| {
            // Keep syncing in the background.
            w.set_visible(false);
            glib::Propagation::Stop
        });
        // Refresh "2 min fa" labels.
        glib::timeout_add_seconds_local(
            30,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let ids: Vec<String> = app.rows.borrow().keys().cloned().collect();
                    for id in ids {
                        app.update_folder_row(&id);
                    }
                    app.update_status_card();
                    app.refresh_activity();
                    glib::ControlFlow::Continue
                }
            ),
        );
    }

    fn setup_actions(self: &Rc<Self>) {
        let add = |name: &str, f: Box<dyn Fn(&Rc<App>)>| {
            let action = gio::SimpleAction::new(name, None);
            let app = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(app) = app.upgrade() {
                    f(&app);
                }
            });
            self.gtk_app.add_action(&action);
        };
        add(
            "quit",
            Box::new(|app| {
                app.shutdown();
                app.gtk_app.quit();
            }),
        );
        add("preferences", Box::new(ui_prefs::show));
        add("about", Box::new(|app| show_about(app.window())));
        add(
            "add-folder",
            Box::new(|app| ui_folder::add_folder_dialog(app, None)),
        );
        add(
            "open-web",
            Box::new(|app| {
                if let Some(c) = app.client.borrow().as_ref() {
                    open_uri(&c.web_url(""));
                }
            }),
        );
        add(
            "sign-out",
            Box::new(|app| {
                let app2 = app.clone();
                confirm(
                app.window(),
                "Vuoi scollegare questo account?",
                "Le cartelle smettono di sincronizzarsi. I file già presenti sul computer restano dove sono.",
                "Scollega",
                true,
                move || app2.sign_out(),
            );
            }),
        );
        add(
            "show-conflicts",
            Box::new(|app| {
                app.present();
                app.show_page("conflicts");
            }),
        );
        add("sync-now", Box::new(|app| app.sync_now(None)));
        self.gtk_app
            .set_accels_for_action("app.quit", &["<Control>q"]);
        self.gtk_app
            .set_accels_for_action("app.preferences", &["<Control>comma"]);
        self.gtk_app
            .set_accels_for_action("app.sync-now", &["F5", "<Control>r"]);
        self.gtk_app
            .set_accels_for_action("window.close", &["<Control>w"]);
    }
}

// --------------------------------------------------------------- D-Bus host

impl integration::Host for App {
    fn status(&self) -> SharedStatus {
        self.status.clone()
    }

    fn sync_now(&self) {
        App::sync_now(self, None);
    }

    fn show_window(&self) {
        self.present();
    }

    fn open_web(&self, path: PathBuf) {
        let cfg = self.config.borrow();
        let (Some(folder), Some(client)) =
            (cfg.folder_for_path(&path), self.client.borrow().clone())
        else {
            return;
        };
        let rel = path
            .strip_prefix(&folder.local)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let target = if path.is_dir() {
            rel
        } else {
            rel.rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default()
        };
        let remote = [folder.remote.as_str(), target.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("/");
        open_uri(&client.web_url(&remote));
    }

    fn share_link(&self, path: PathBuf, done: Box<dyn FnOnce(Result<String, String>)>) {
        let cfg = self.config.borrow();
        let (Some(folder), Some(client)) =
            (cfg.folder_for_path(&path), self.client.borrow().clone())
        else {
            done(Err("Il file non è in una cartella sincronizzata".into()));
            return;
        };
        let rel = path
            .strip_prefix(&folder.local)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let remote = [folder.remote.as_str(), rel.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("/");
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || client.share_link(&remote).map_err(|e| e.0))
                .await
                .unwrap_or_else(|_| Err("Errore interno".into()));
            done(res);
        });
    }

    fn exclude(&self, path: PathBuf) -> Result<(), String> {
        let cfg = self.config.borrow();
        let folder = cfg
            .folder_for_path(&path)
            .ok_or("Il file non è in una cartella sincronizzata")?;
        let rel = path
            .strip_prefix(&folder.local)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .to_string();
        let mut lines = sync::read_user_excludes(&folder.local);
        let pattern = if path.is_dir() {
            format!("{rel}/")
        } else {
            rel
        };
        if !lines.contains(&pattern) {
            lines.push(pattern);
        }
        sync::write_user_excludes(&folder.local, &lines).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------- building

fn nav_row(icon: &str, text: &str, name: &str, badge: Option<&gtk::Label>) -> gtk::ListBoxRow {
    let b = hbox(10);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    b.set_margin_start(6);
    b.set_margin_end(6);
    b.append(&gtk::Image::from_icon_name(icon));
    let l = label(text, &[]);
    l.set_hexpand(true);
    b.append(&l);
    if let Some(badge) = badge {
        b.append(badge);
    }
    let row = gtk::ListBoxRow::builder().child(&b).build();
    row.set_widget_name(name);
    row
}

fn action_row(icon: &str, text: &str, action: &str) -> gtk::Button {
    let b = hbox(10);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(&label(text, &[]));
    let btn = gtk::Button::builder().child(&b).action_name(action).build();
    btn.add_css_class("flat");
    btn.add_css_class("ed-sidebar-button");
    btn
}

fn build_ui(gtk_app: &gtk::Application) -> Ui {
    let window = gtk::ApplicationWindow::builder()
        .application(gtk_app)
        .title(config::APP_NAME)
        .default_width(1000)
        .default_height(680)
        .icon_name(config::APP_ID)
        .build();

    // Header bar: like the mockup, the title in the middle and the actions on
    // the right.
    let header = gtk::HeaderBar::new();
    header.add_css_class("titlebar");
    header.add_css_class(granite::STYLE_CLASS_DEFAULT_DECORATION);
    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    section.append(Some("Aggiungi cartella…"), Some("app.add-folder"));
    section.append(Some("Preferenze"), Some("app.preferences"));
    menu.append_section(None, &section);
    let section = gio::Menu::new();
    section.append(Some("Informazioni su Elementary Drive"), Some("app.about"));
    section.append(Some("Esci"), Some("app.quit"));
    menu.append_section(None, &section);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu")
        .menu_model(&menu)
        .tooltip_text("Menu")
        .primary(true)
        .build();
    menu_button.add_css_class("large-icons");
    let pause_button = icon_button("media-playback-pause-symbolic", "Metti in pausa");
    pause_button.add_css_class("flat");
    let sync_button = icon_button("view-refresh-symbolic", "Sincronizza ora (F5)");
    sync_button.add_css_class("flat");
    // On Linux Mint the app looks like an XApp: normal title bar from the
    // window manager, a menu bar and a toolbar. Elsewhere, elementary style.
    let xapp = crate::desktop::xapp_look();
    let top = vbox(0);
    if xapp {
        window.add_css_class("ed-xapp");
        let menubar = gio::Menu::new();
        let file = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some("Aggiungi cartella…"), Some("app.add-folder"));
        section.append(Some("Sincronizza ora"), Some("app.sync-now"));
        file.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("Apri Nextcloud nel browser"), Some("app.open-web"));
        section.append(Some("Scollega account…"), Some("app.sign-out"));
        file.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("Chiudi finestra"), Some("window.close"));
        section.append(Some("Esci"), Some("app.quit"));
        file.append_section(None, &section);
        menubar.append_submenu(Some("_File"), &file);
        let edit = gio::Menu::new();
        edit.append(Some("Preferenze"), Some("app.preferences"));
        menubar.append_submenu(Some("_Modifica"), &edit);
        let help = gio::Menu::new();
        help.append(Some("Informazioni"), Some("app.about"));
        menubar.append_submenu(Some("_Aiuto"), &help);
        top.append(&gtk::PopoverMenuBar::from_model(Some(&menubar)));

        let toolbar = hbox(4);
        toolbar.add_css_class("toolbar");
        toolbar.add_css_class("ed-toolbar");
        sync_button.set_child(Some(&labelled_icon(
            "view-refresh-symbolic",
            "Sincronizza ora",
        )));
        pause_button.set_child(Some(&labelled_icon(
            "media-playback-pause-symbolic",
            "Metti in pausa",
        )));
        toolbar.append(&sync_button);
        toolbar.append(&pause_button);
        top.append(&toolbar);
        top.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    } else {
        header.pack_end(&menu_button);
        header.pack_end(&pause_button);
        header.pack_end(&sync_button);
        window.set_titlebar(Some(&header));
    }

    // ---- sidebar
    let sidebar = vbox(4);
    sidebar.add_css_class("sidebar");
    sidebar.add_css_class("ed-sidebar");
    sidebar.set_size_request(250, -1);

    let account = hbox(10);
    account.set_margin_top(14);
    account.set_margin_bottom(8);
    account.set_margin_start(14);
    account.set_margin_end(14);
    account.append(&app_icon(40));
    let account_text = vbox(0);
    let account_name = label("", &["ed-row-title"]);
    account_name.set_wrap(false);
    account_name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let account_address = small_dim("");
    account_address.set_wrap(false);
    account_address.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    account_text.append(&account_name);
    account_text.append(&account_address);
    account_text.set_valign(gtk::Align::Center);
    account.append(&account_text);
    sidebar.append(&account);

    let h = granite::HeaderLabel::new("Sincronizzazione");
    h.set_margin_start(14);
    sidebar.append(&h);
    let folders_badge = label("0", &["badge"]);
    let conflicts_badge = label("0", &["badge", "ed-badge-red"]);
    let nav = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Browse)
        .build();
    nav.add_css_class("ed-nav");
    nav.append(&nav_row(
        "folder-symbolic",
        "Cartelle",
        "folders",
        Some(&folders_badge),
    ));
    nav.append(&nav_row(
        "document-open-recent-symbolic",
        "Attività recenti",
        "activity",
        None,
    ));
    nav.append(&nav_row(
        "dialog-warning-symbolic",
        "Conflitti",
        "conflicts",
        Some(&conflicts_badge),
    ));
    nav.select_row(nav.row_at_index(0).as_ref());
    sidebar.append(&nav);

    let h = granite::HeaderLabel::new("Account");
    h.set_margin_start(14);
    h.set_margin_top(8);
    sidebar.append(&h);
    let account_actions = vbox(0);
    account_actions.set_margin_start(6);
    account_actions.set_margin_end(6);
    account_actions.append(&action_row(
        "preferences-system-symbolic",
        "Preferenze",
        "app.preferences",
    ));
    account_actions.append(&action_row(
        "web-browser-symbolic",
        "Apri Nextcloud nel browser",
        "app.open-web",
    ));
    account_actions.append(&action_row(
        "system-log-out-symbolic",
        "Scollega account…",
        "app.sign-out",
    ));
    sidebar.append(&account_actions);

    let spacer = vbox(0);
    spacer.set_vexpand(true);
    sidebar.append(&spacer);
    let quota = vbox(6);
    quota.set_margin_start(14);
    quota.set_margin_end(14);
    quota.set_margin_bottom(14);
    let quota_line = hbox(6);
    let ql = small_dim("Spazio usato");
    ql.set_hexpand(true);
    let quota_label = small_dim("—");
    quota_line.append(&ql);
    quota_line.append(&quota_label);
    let quota_bar = gtk::LevelBar::builder()
        .min_value(0.0)
        .max_value(1.0)
        .build();
    quota_bar.update_property(&[gtk::accessible::Property::Label(
        "Spazio usato su Nextcloud",
    )]);
    quota.append(&quota_line);
    quota.append(&quota_bar);
    sidebar.append(&quota);

    // ---- folders page
    let folders_page = vbox(18);
    folders_page.set_margin_top(24);
    folders_page.set_margin_bottom(24);
    folders_page.set_margin_start(28);
    folders_page.set_margin_end(28);

    let card = hbox(16);
    card.add_css_class("card");
    card.add_css_class("ed-status-card");
    let status_icon = gtk::Image::from_icon_name("object-select-symbolic");
    status_icon.set_pixel_size(24);
    status_icon.add_css_class("ed-status-icon");
    status_icon.set_valign(gtk::Align::Center);
    let status_text = vbox(2);
    status_text.set_hexpand(true);
    status_text.set_valign(gtk::Align::Center);
    let status_title = label("", &["title-4"]);
    let status_sub = dim("");
    status_sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status_sub.set_wrap(false);
    status_text.append(&status_title);
    status_text.append(&status_sub);
    let status_button = button("Sincronizza ora");
    status_button.set_valign(gtk::Align::Center);
    card.append(&status_icon);
    card.append(&status_text);
    card.append(&status_button);
    folders_page.append(&card);

    let head = hbox(12);
    let head_text = vbox(2);
    head_text.set_hexpand(true);
    head_text.append(&label("Cartelle sincronizzate", &["title-3"]));
    head_text.append(&dim(
        "Le cartelle restano allineate con il tuo Nextcloud in entrambe le direzioni.",
    ));
    let add_button = gtk::Button::builder().action_name("app.add-folder").build();
    let add_content = hbox(6);
    add_content.append(&gtk::Image::from_icon_name("list-add-symbolic"));
    add_content.append(&gtk::Label::new(Some("Aggiungi cartella")));
    add_button.set_child(Some(&add_content));
    add_button.add_css_class("suggested-action");
    add_button.set_valign(gtk::Align::End);
    head.append(&head_text);
    head.append(&add_button);
    folders_page.append(&head);

    let folder_list = card_list();
    folders_page.append(&folder_list);
    folders_page.append(&label("Attività recenti", &["title-4"]));
    let recent_box = vbox(8);
    folders_page.append(&recent_box);
    let folders_scroll = gtk::ScrolledWindow::builder()
        .child(&folders_page)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();

    // ---- activity page
    let activity_page = vbox(12);
    activity_page.set_margin_top(24);
    activity_page.set_margin_start(28);
    activity_page.set_margin_end(28);
    activity_page.set_margin_bottom(24);
    activity_page.append(&label("Attività recenti", &["title-3"]));
    let activity_list = card_list();
    activity_page.append(&activity_list);
    let activity_scroll = gtk::ScrolledWindow::builder()
        .child(&activity_page)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    // ---- conflicts page
    let conflicts_page = vbox(12);
    conflicts_page.set_margin_top(24);
    conflicts_page.set_margin_start(28);
    conflicts_page.set_margin_end(28);
    conflicts_page.set_margin_bottom(24);
    conflicts_page.append(&label("Conflitti", &["title-3"]));
    conflicts_page.append(&dim("Questi file sono stati modificati sia su questo computer sia su Nextcloud dopo l'ultima sincronizzazione. Scegli quale versione tenere."));
    let conflict_list = vbox(12);
    conflicts_page.append(&conflict_list);
    let conflicts_scroll = gtk::ScrolledWindow::builder()
        .child(&conflicts_page)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    let detail = vbox(0);
    let detail_scroll = gtk::ScrolledWindow::builder()
        .child(&detail)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .hexpand(true)
        .build();
    pages.add_named(&folders_scroll, Some("folders"));
    pages.add_named(&activity_scroll, Some("activity"));
    pages.add_named(&conflicts_scroll, Some("conflicts"));
    pages.add_named(&detail_scroll, Some("detail"));

    let paned = gtk::Paned::builder()
        .start_child(&sidebar)
        .end_child(&pages)
        .shrink_start_child(false)
        .resize_start_child(false)
        .position(250)
        .build();

    let login = ui_login::LoginView::new();
    let root = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    root.add_named(&login.widget, Some("welcome"));
    root.add_named(&paned, Some("main"));
    root.set_vexpand(true);
    top.append(&root);
    window.set_child(Some(&top));

    // The header actions make no sense before login.
    pause_button.set_visible(false);
    sync_button.set_visible(false);
    menu_button.set_visible(false);
    root.connect_visible_child_notify(glib::clone!(
        #[weak]
        pause_button,
        #[weak]
        sync_button,
        // Strong: with the XApp look the menu button is not in the window.
        #[strong]
        menu_button,
        move |root| {
            let main = root.visible_child_name().as_deref() == Some("main");
            pause_button.set_visible(main);
            sync_button.set_visible(main);
            menu_button.set_visible(main);
        }
    ));

    Ui {
        window,
        root,
        pages,
        nav,
        account_name,
        account_address,
        quota_label,
        quota_bar,
        folders_badge,
        conflicts_badge,
        status_icon,
        status_title,
        status_sub,
        status_button,
        folder_list,
        recent_box,
        activity_list,
        conflict_list,
        detail,
        pause_button,
        sync_button,
        login,
    }
}

fn show_about(parent: &gtk::ApplicationWindow) {
    let about = gtk::AboutDialog::builder()
        .transient_for(parent)
        .modal(true)
        .program_name(config::APP_NAME)
        .logo_icon_name(config::APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .comments("Sincronizza le tue cartelle con Nextcloud, integrato con il file manager (File di elementary OS, Nemo di Linux Mint).")
        .license_type(gtk::License::Gpl30)
        .website("https://github.com/danielecamnasio/elementary-drive")
        .authors([
            "Gli autori di Elementary Drive",
            "Basato su Celeste di Hunter Wittenborn",
        ])
        .build();
    about.present();
}

/// Icon and text for the XApp toolbar buttons.
fn labelled_icon(icon: &str, text: &str) -> gtk::Box {
    let b = hbox(6);
    b.append(&gtk::Image::from_icon_name(icon));
    let l = gtk::Label::new(Some(text));
    l.set_widget_name("label");
    b.append(&l);
    b
}
