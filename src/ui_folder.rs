//! "Aggiungi una cartella" dialog, the folder detail page and conflict cards.

use crate::app::App;
use crate::config::{self, Folder};
use crate::sync::{self, Conflict, Resolution};
use crate::widgets::*;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

// ------------------------------------------------------------ remote tree

/// A remote folder in the tree. Its children are loaded when expanded.
fn remote_node(path: &str, name: &str, synced: bool) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new((path.to_string(), name.to_string(), synced))
}

fn node_data(obj: &glib::Object) -> (String, String, bool) {
    obj.downcast_ref::<glib::BoxedAnyObject>()
        .map(|b| b.borrow::<(String, String, bool)>().clone())
        .unwrap_or_default()
}

pub fn add_folder_dialog(app: &Rc<App>, preset_local: Option<PathBuf>) {
    let Some(client) = app.client.borrow().clone() else {
        return;
    };
    let synced_remotes: Vec<String> = app
        .config
        .borrow()
        .folders
        .iter()
        .map(|f| f.remote.clone())
        .collect();

    let win = gtk::Window::builder()
        .transient_for(app.window())
        .modal(true)
        .title("Aggiungi una cartella")
        .default_width(620)
        .default_height(620)
        .build();
    win.add_css_class("dialog");
    let header = gtk::HeaderBar::new();
    header.set_show_title_buttons(false);
    header.add_css_class("flat");
    header.set_title_widget(Some(&gtk::Label::new(None)));
    win.set_titlebar(Some(&header));

    let content = vbox(16);
    content.set_margin_start(24);
    content.set_margin_end(24);
    content.set_margin_bottom(18);

    let top = hbox(16);
    let ic = gtk::Overlay::new();
    ic.set_child(Some(&folder_icon(48)));
    let badge = app_icon(24);
    badge.set_halign(gtk::Align::End);
    badge.set_valign(gtk::Align::End);
    ic.add_overlay(&badge);
    ic.set_valign(gtk::Align::Start);
    top.append(&ic);
    let tt = vbox(4);
    tt.append(&label("Aggiungi una cartella", &["title-3"]));
    tt.append(&dim(
        "Scegli quale cartella del computer tenere allineata con quale cartella su Nextcloud.",
    ));
    top.append(&tt);
    content.append(&top);

    // Local folder.
    let local_label = label("Sul computer", &["ed-field-label"]);
    content.append(&local_label);
    let local_row = hbox(8);
    let local_entry = gtk::Entry::builder().hexpand(true).build();
    local_label.set_mnemonic_widget(Some(&local_entry));
    local_entry.update_property(&[gtk::accessible::Property::Label("Cartella sul computer")]);
    let choose = button("Scegli…");
    local_row.append(&local_entry);
    local_row.append(&choose);
    content.append(&local_row);
    if let Some(p) = preset_local {
        local_entry.set_text(&p.to_string_lossy());
    }

    // Remote tree.
    let remote_head = hbox(8);
    let rl = label("Su Nextcloud", &["ed-field-label"]);
    rl.set_hexpand(true);
    let new_folder = gtk::MenuButton::builder().label("Nuova cartella").build();
    remote_head.append(&rl);
    remote_head.append(&new_folder);
    content.append(&remote_head);

    let root_store = gio::ListStore::new::<glib::BoxedAnyObject>();
    root_store.append(&remote_node(
        "",
        "Il mio Nextcloud",
        synced_remotes.iter().any(|r| r.is_empty()),
    ));
    let stores: Rc<RefCell<std::collections::HashMap<String, gio::ListStore>>> = Default::default();
    let tree = gtk::TreeListModel::new(
        root_store.clone(),
        false,
        false,
        glib::clone!(
            #[strong]
            client,
            #[strong]
            stores,
            #[strong]
            synced_remotes,
            move |obj| {
                let (path, _, _) = node_data(obj);
                let store = gio::ListStore::new::<glib::BoxedAnyObject>();
                stores.borrow_mut().insert(path.clone(), store.clone());
                load_children(&client, &path, &store, &synced_remotes);
                Some(store.upcast())
            }
        ),
    );
    let selection = gtk::SingleSelection::new(Some(tree.clone()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let row = hbox(8);
        row.append(&gtk::Image::from_icon_name("folder"));
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.set_hexpand(true);
        row.append(&name);
        let note = small_dim("");
        row.append(&note);
        let exp = gtk::TreeExpander::new();
        exp.set_child(Some(&row));
        item.set_child(Some(&exp));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let exp = item.child().and_downcast::<gtk::TreeExpander>().unwrap();
        let row = item.item().and_downcast::<gtk::TreeListRow>().unwrap();
        exp.set_list_row(Some(&row));
        let (_, name, synced) = node_data(&row.item().unwrap());
        let b = exp.child().and_downcast::<gtk::Box>().unwrap();
        let lbl = b
            .first_child()
            .unwrap()
            .next_sibling()
            .and_downcast::<gtk::Label>()
            .unwrap();
        let note = b.last_child().and_downcast::<gtk::Label>().unwrap();
        lbl.set_label(&name);
        note.set_label(if synced { "sincronizzata" } else { "" });
    });
    let view = gtk::ListView::new(Some(selection.clone()), Some(factory));
    view.update_property(&[gtk::accessible::Property::Label("Cartelle su Nextcloud")]);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&view)
        .vexpand(true)
        .min_content_height(220)
        .build();
    scroll.add_css_class("frame");
    content.append(&scroll);
    if let Some(first) = tree.row(0) {
        first.set_expanded(true);
    }
    let path_label = small_dim("Percorso: /");
    content.append(&path_label);

    let selected_remote = Rc::new(RefCell::new(String::new()));
    selection.connect_selected_item_notify(glib::clone!(
        #[strong]
        selected_remote,
        #[weak]
        path_label,
        move |sel| {
            if let Some(row) = sel.selected_item().and_downcast::<gtk::TreeListRow>() {
                let (path, _, _) = node_data(&row.item().unwrap());
                path_label.set_label(&format!("Percorso: /{path}"));
                *selected_remote.borrow_mut() = path;
            }
        }
    ));

    // "Nuova cartella" popover.
    let pop_box = hbox(6);
    pop_box.set_margin_top(6);
    pop_box.set_margin_bottom(6);
    pop_box.set_margin_start(6);
    pop_box.set_margin_end(6);
    let new_name = gtk::Entry::builder()
        .placeholder_text("Nome della cartella")
        .build();
    let create = suggested("Crea");
    pop_box.append(&new_name);
    pop_box.append(&create);
    let popover = gtk::Popover::builder().child(&pop_box).build();
    new_folder.set_popover(Some(&popover));
    let do_create = glib::clone!(
        #[strong]
        client,
        #[strong]
        selected_remote,
        #[strong]
        stores,
        #[weak]
        new_name,
        #[weak]
        popover,
        #[weak]
        win,
        move || {
            let name = new_name.text().trim().replace('/', "-");
            if name.is_empty() {
                return;
            }
            let parent = selected_remote.borrow().clone();
            let path = if parent.is_empty() {
                name.clone()
            } else {
                format!("{parent}/{name}")
            };
            let c = client.clone();
            let stores = stores.clone();
            popover.popdown();
            new_name.set_text("");
            glib::spawn_future_local(async move {
                let p = path.clone();
                match gio::spawn_blocking(move || c.mkcol(&p)).await {
                    Ok(Ok(())) => {
                        if let Some(store) = stores.borrow().get(&parent) {
                            store.append(&remote_node(&path, &name, false));
                        }
                    }
                    Ok(Err(e)) => error(&win, "Impossibile creare la cartella", &e.0),
                    Err(_) => {}
                }
            });
        }
    );
    let dc = do_create.clone();
    create.connect_clicked(move |_| dc());
    new_name.connect_activate(move |_| do_create());

    let skip_hidden = gtk::CheckButton::with_label(
        "Non sincronizzare file nascosti e temporanei (.~lock, .cache, *.tmp)",
    );
    skip_hidden.set_active(true);
    content.append(&skip_hidden);

    let buttons = hbox(8);
    buttons.set_halign(gtk::Align::End);
    let cancel = button("Annulla");
    let add = suggested("Aggiungi e sincronizza");
    buttons.append(&cancel);
    buttons.append(&add);
    content.append(&buttons);
    win.set_child(Some(&content));
    win.set_default_widget(Some(&add));

    choose.connect_clicked(glib::clone!(
        #[weak]
        win,
        #[weak]
        local_entry,
        move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Scegli la cartella sul computer")
                .modal(true)
                .build();
            dialog.select_folder(Some(&win), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        local_entry.set_text(&p.to_string_lossy());
                    }
                }
            });
        }
    ));
    cancel.connect_clicked(glib::clone!(
        #[weak]
        win,
        move |_| win.close()
    ));
    add.connect_clicked(glib::clone!(
        #[weak]
        app,
        #[weak]
        win,
        #[weak]
        local_entry,
        #[weak]
        skip_hidden,
        #[strong]
        selected_remote,
        move |_| {
            let text = local_entry.text().trim().to_string();
            let local = if let Some(rest) = text.strip_prefix("~/") {
                glib::home_dir().join(rest)
            } else {
                PathBuf::from(&text)
            };
            let remote = selected_remote.borrow().clone();
            if text.is_empty() || !local.is_absolute() {
                error(
                    &win,
                    "Scegli una cartella sul computer",
                    "Usa il pulsante “Scegli…” per indicarla.",
                );
                return;
            }
            if !local.exists() {
                if let Err(e) = std::fs::create_dir_all(&local) {
                    error(&win, "Impossibile creare la cartella", &e.to_string());
                    return;
                }
            }
            if !local.is_dir() {
                error(
                    &win,
                    "Il percorso scelto non è una cartella",
                    &config::fmt_home(&local),
                );
                return;
            }
            let overlap = app
                .config
                .borrow()
                .folders
                .iter()
                .find(|f| f.local.starts_with(&local) || local.starts_with(&f.local))
                .map(|f| f.name.clone());
            if let Some(name) = overlap {
                error(
                    &win,
                    "Questa cartella è già sincronizzata",
                    &format!("Si sovrappone alla cartella “{name}”. Scegli una cartella diversa."),
                );
                return;
            }
            let name = if remote.is_empty() && app.config.borrow().folders.is_empty() {
                "Drive".to_string()
            } else {
                local
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Drive".into())
            };
            let id = app.config.borrow().new_folder_id();
            app.add_folder(Folder {
                id,
                name,
                local,
                remote,
                enabled: true,
                skip_hidden: skip_hidden.is_active(),
            });
            win.close();
        }
    ));
    win.present();
}

fn load_children(
    client: &crate::nextcloud::Client,
    path: &str,
    store: &gio::ListStore,
    synced: &[String],
) {
    let c = client.clone();
    let p = path.to_string();
    let store = store.clone();
    let synced = synced.to_vec();
    glib::spawn_future_local(async move {
        let res = gio::spawn_blocking(move || c.list(&p)).await;
        if let Ok(Ok(mut items)) = res {
            items.retain(|i| i.is_dir);
            items.sort_by_key(|i| i.path.to_lowercase());
            for i in items {
                let name = i.path.rsplit('/').next().unwrap_or(&i.path).to_string();
                store.append(&remote_node(&i.path, &name, synced.contains(&i.path)));
            }
        }
    });
}

// ------------------------------------------------------------- conflicts

fn version_box(title: &str, size: u64, mtime: i64) -> gtk::Box {
    let b = vbox(2);
    b.add_css_class("ed-version");
    b.set_hexpand(true);
    b.append(&label(title, &["ed-row-title"]));
    b.append(&small_dim(&format!(
        "Modificato {} · {}",
        relative_time(mtime),
        human_size(size)
    )));
    b
}

pub fn conflict_card(app: &Rc<App>, folder: &Folder, list: &[Conflict]) -> gtk::ListBox {
    let lb = card_list();
    for c in list {
        let b = vbox(10);
        b.set_margin_top(12);
        b.set_margin_bottom(12);
        b.set_margin_start(14);
        b.set_margin_end(14);
        let top = hbox(12);
        let ic = gtk::Image::from_icon_name("text-x-generic");
        ic.set_pixel_size(32);
        top.append(&ic);
        let t = vbox(2);
        t.append(&label(
            c.rel.rsplit('/').next().unwrap_or(&c.rel),
            &["ed-row-title"],
        ));
        t.append(&small_dim(&format!(
            "{}/{}",
            config::fmt_home(&folder.local),
            c.rel
        )));
        top.append(&t);
        b.append(&top);
        let versions = hbox(10);
        versions.set_homogeneous(true);
        versions.append(&version_box("Questo computer", c.local_size, c.local_mtime));
        versions.append(&version_box("Nextcloud", c.remote_size, c.remote_mtime));
        b.append(&versions);
        let actions = hbox(8);
        actions.set_halign(gtk::Align::End);
        for (text, how, sugg) in [
            ("Tieni la mia", Resolution::KeepLocal, false),
            ("Tieni quella del server", Resolution::KeepRemote, false),
            ("Tieni entrambe", Resolution::KeepBoth, true),
        ] {
            let btn = if sugg { suggested(text) } else { button(text) };
            let (fid, rel) = (folder.id.clone(), c.rel.clone());
            btn.connect_clicked(glib::clone!(
                #[weak]
                app,
                #[weak]
                b,
                move |_| {
                    b.set_sensitive(false);
                    app.resolve(&fid, &rel, how);
                }
            ));
            actions.append(&btn);
        }
        b.append(&actions);
        lb.append(&b);
    }
    lb
}

// ------------------------------------------------------------ detail page

pub fn detail_page(app: &Rc<App>, folder: &Folder) -> gtk::Box {
    let page = vbox(14);
    page.set_margin_top(18);
    page.set_margin_bottom(24);
    page.set_margin_start(28);
    page.set_margin_end(28);

    let back = gtk::Button::builder().build();
    let bc = hbox(4);
    bc.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
    bc.append(&gtk::Label::new(Some("Cartelle")));
    back.set_child(Some(&bc));
    back.add_css_class(granite::STYLE_CLASS_BACK_BUTTON);
    back.set_halign(gtk::Align::Start);
    back.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| app.show_page("folders")
    ));
    page.append(&back);

    let head = hbox(14);
    head.append(&folder_icon(48));
    let ht = vbox(2);
    ht.append(&label(&folder.name, &["title-2"]));
    ht.append(&dim(&format!(
        "{} ⇄ {}",
        config::fmt_home(&folder.local),
        folder.remote_display()
    )));
    head.append(&ht);
    page.append(&head);

    let grid = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    grid.set_homogeneous(false);
    let left = vbox(10);
    left.set_hexpand(true);
    let right = vbox(10);
    right.set_size_request(340, -1);
    grid.append(&left);
    grid.append(&right);
    page.append(&grid);

    // Conflicts.
    let list = app
        .conflicts
        .borrow()
        .get(&folder.id)
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        let ok = hbox(8);
        let i = gtk::Image::from_icon_name("object-select-symbolic");
        i.add_css_class("success");
        ok.append(&i);
        ok.append(&label("Nessun conflitto", &["title-4"]));
        left.append(&ok);
        left.append(&dim("Quando un file cambia sia qui che su Nextcloud lo trovi qui, per scegliere quale versione tenere."));
    } else {
        let h = hbox(8);
        let i = gtk::Image::from_icon_name("dialog-warning-symbolic");
        i.add_css_class("error");
        h.append(&i);
        let n = list.len();
        h.append(&label(
            &if n == 1 {
                "1 conflitto da risolvere".into()
            } else {
                format!("{n} conflitti da risolvere")
            },
            &["title-4", "error"],
        ));
        left.append(&h);
        left.append(&conflict_card(app, folder, &list));
        left.append(&small_dim("“Tieni entrambe” salva la copia del server accanto alla tua, con “(conflitto data)” nel nome."));
    }

    // Exclusions.
    let eh = hbox(8);
    let et = vbox(2);
    et.set_hexpand(true);
    et.append(&label("File e cartelle esclusi", &["title-4"]));
    et.append(&small_dim(&format!(
        "Schemi come *.tmp o build/, salvati in {}",
        config::EXCLUDE_FILE
    )));
    eh.append(&et);
    right.append(&eh);
    let ex_list = card_list();
    right.append(&ex_list);
    let local = folder.local.clone();
    let refresh: Rc<RefCell<Option<Box<dyn Fn()>>>> = Default::default();
    let r2 = refresh.clone();
    let render = glib::clone!(
        #[weak]
        ex_list,
        #[strong]
        local,
        move || {
            clear_list(&ex_list);
            let lines = sync::read_user_excludes(&local);
            for (i, line) in lines.iter().enumerate() {
                let row = hbox(8);
                row.set_margin_start(12);
                row.set_margin_end(6);
                row.set_margin_top(4);
                row.set_margin_bottom(4);
                let l = label(line, &["monospace"]);
                l.set_hexpand(true);
                row.append(&l);
                let rm = flat_icon_button("list-remove-symbolic", &format!("Rimuovi {line}"));
                let local = local.clone();
                let r2 = r2.clone();
                rm.connect_clicked(move |_| {
                    let mut lines = sync::read_user_excludes(&local);
                    if i < lines.len() {
                        lines.remove(i);
                        let _ = sync::write_user_excludes(&local, &lines);
                    }
                    if let Some(f) = r2.borrow().as_ref() {
                        f();
                    }
                });
                row.append(&rm);
                ex_list.append(&row);
            }
            // Entry for a new pattern.
            let row = hbox(8);
            row.set_margin_start(8);
            row.set_margin_end(8);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            let entry = gtk::Entry::builder()
                .placeholder_text("es. build/ oppure *.log")
                .hexpand(true)
                .build();
            entry.add_css_class("monospace");
            entry.update_property(&[gtk::accessible::Property::Label(
                "Nuovo schema da escludere",
            )]);
            let apply = suggested("Aggiungi");
            apply.set_sensitive(false);
            entry.connect_changed(glib::clone!(
                #[weak]
                apply,
                move |e| {
                    let t = e.text();
                    let ok = !t.trim().is_empty()
                        && glob::Pattern::new(t.trim().trim_end_matches('/')).is_ok();
                    apply.set_sensitive(ok);
                    if ok || t.is_empty() {
                        e.remove_css_class("error");
                    } else {
                        e.add_css_class("error");
                    }
                }
            ));
            let local2 = local.clone();
            let r3 = r2.clone();
            let add = move |e: &gtk::Entry| {
                let t = e.text().trim().to_string();
                if t.is_empty() || glob::Pattern::new(t.trim_end_matches('/')).is_err() {
                    return;
                }
                let mut lines = sync::read_user_excludes(&local2);
                if !lines.contains(&t) {
                    lines.push(t);
                    let _ = sync::write_user_excludes(&local2, &lines);
                }
                if let Some(f) = r3.borrow().as_ref() {
                    f();
                }
            };
            let add2 = add.clone();
            apply.connect_clicked(glib::clone!(
                #[weak]
                entry,
                move |_| add(&entry)
            ));
            entry.connect_activate(move |e| add2(e));
            row.append(&entry);
            row.append(&apply);
            ex_list.append(&row);
        }
    );
    render();
    *refresh.borrow_mut() = Some(Box::new(render));

    // Options.
    let oh = label("Opzioni", &["title-4"]);
    oh.set_margin_top(10);
    right.append(&oh);
    let opts = card_list();
    let auto_row = hbox(8);
    auto_row.set_margin_start(12);
    auto_row.set_margin_end(12);
    auto_row.set_margin_top(10);
    auto_row.set_margin_bottom(10);
    let al = label("Sincronizza automaticamente", &[]);
    al.set_hexpand(true);
    let auto = gtk::Switch::builder()
        .active(folder.enabled)
        .valign(gtk::Align::Center)
        .build();
    auto.update_property(&[gtk::accessible::Property::Label(
        "Sincronizza automaticamente",
    )]);
    auto_row.append(&al);
    auto_row.append(&auto);
    opts.append(&auto_row);
    let hidden_row = hbox(8);
    hidden_row.set_margin_start(12);
    hidden_row.set_margin_end(12);
    hidden_row.set_margin_top(10);
    hidden_row.set_margin_bottom(10);
    let hl = label("Salta file nascosti e temporanei", &[]);
    hl.set_hexpand(true);
    let hidden = gtk::Switch::builder()
        .active(folder.skip_hidden)
        .valign(gtk::Align::Center)
        .build();
    hidden.update_property(&[gtk::accessible::Property::Label(
        "Salta file nascosti e temporanei",
    )]);
    hidden_row.append(&hl);
    hidden_row.append(&hidden);
    opts.append(&hidden_row);
    let name_row = hbox(8);
    name_row.set_margin_start(12);
    name_row.set_margin_end(12);
    name_row.set_margin_top(6);
    name_row.set_margin_bottom(6);
    let nl = label("Nome nel file manager", &[]);
    nl.set_hexpand(true);
    let name_entry = gtk::Entry::builder()
        .text(&folder.name)
        .width_chars(14)
        .build();
    name_entry.update_property(&[gtk::accessible::Property::Label("Nome nel file manager")]);
    name_row.append(&nl);
    name_row.append(&name_entry);
    opts.append(&name_row);
    right.append(&opts);

    let id = folder.id.clone();
    auto.connect_state_set(glib::clone!(
        #[weak]
        app,
        #[strong]
        id,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, on| {
            let id2 = id.clone();
            app.apply_config(
                move |c| {
                    c.folders
                        .iter_mut()
                        .filter(|f| f.id == id2)
                        .for_each(|f| f.enabled = on)
                },
                None,
            );
            glib::Propagation::Proceed
        }
    ));
    hidden.connect_state_set(glib::clone!(
        #[weak]
        app,
        #[strong]
        id,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, on| {
            let id2 = id.clone();
            app.apply_config(
                move |c| {
                    c.folders
                        .iter_mut()
                        .filter(|f| f.id == id2)
                        .for_each(|f| f.skip_hidden = on)
                },
                None,
            );
            glib::Propagation::Proceed
        }
    ));
    name_entry.connect_activate(glib::clone!(
        #[weak]
        app,
        #[strong]
        id,
        move |e| {
            let name = e.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            let id2 = id.clone();
            app.apply_config(
                move |c| {
                    c.folders
                        .iter_mut()
                        .filter(|f| f.id == id2)
                        .for_each(|f| f.name = name.clone())
                },
                None,
            );
        }
    ));

    // Bottom actions.
    let bottom = hbox(8);
    bottom.set_margin_top(14);
    let open = button(&crate::desktop::FileManager::detect().open_label());
    let lp = folder.local.clone();
    open.connect_clicked(move |_| open_path(&lp));
    let sync_btn = button("Sincronizza ora");
    let sid = folder.id.clone();
    sync_btn.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| app.sync_now(Some(sid.clone()))
    ));
    let spacer = hbox(0);
    spacer.set_hexpand(true);
    let stop = destructive("Smetti di sincronizzare…");
    let (sid, sname, slocal) = (folder.id.clone(), folder.name.clone(), folder.local.clone());
    stop.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| {
            let app2 = app.clone();
            let sid = sid.clone();
            confirm(
                app.window(),
                &format!("Smettere di sincronizzare “{sname}”?"),
                &format!(
                    "I file restano in {} e su Nextcloud, ma le modifiche non verranno più copiate da una parte all'altra.",
                    config::fmt_home(&slocal)
                ),
                "Smetti di sincronizzare",
                true,
                move || app2.remove_folder(&sid),
            );
        }
    ));
    bottom.append(&open);
    bottom.append(&sync_btn);
    bottom.append(&spacer);
    bottom.append(&stop);
    page.append(&bottom);
    page
}
