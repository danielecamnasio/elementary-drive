/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: 2026 The Elementary Drive authors
 *
 * Elementary Drive plugin for File:
 *  - emblems that show the sync state of files inside synced folders;
 *  - an "Elementary Drive" submenu in the context menu.
 *
 * Everything is asked to the Elementary Drive app over D-Bus, without ever
 * starting it: when the app is not running there are no emblems and the
 * menu only offers to open it.
 */

[DBus (name = "io.github.danielecamnasio.ElementaryDrive.Files")]
public interface ElementaryDrive.Service : Object {
    public abstract async string[] get_statuses (string[] paths) throws Error;
    public abstract async void sync_now () throws Error;
    public abstract async void show_window () throws Error;
    public abstract async void open_web (string path) throws Error;
    public abstract async string share_link (string path) throws Error;
    public abstract async void exclude (string path) throws Error;
}

public class Files.Plugins.ElementaryDrive : Files.Plugins.Base {
    private const string BUS_NAME = "io.github.danielecamnasio.ElementaryDrive";
    private const string OBJECT_PATH = "/io/github/danielecamnasio/ElementaryDrive";
    private const string EMBLEM_PREFIX = "emblem-elementary-drive-";
    private const int MAX_KNOWN = 5000;

    private global::ElementaryDrive.Service? service = null;
    private bool app_running = false;
    private string[] roots = {};

    /* Last state seen for each path, and the File objects shown on screen. */
    private HashTable<string, string> states;
    private HashTable<string, Files.File> known;
    private HashTable<string, Files.File> pending;
    private uint flush_id = 0;
    private uint config_id = 0;
    private FileMonitor? monitor = null;

    public ElementaryDrive () {
        states = new HashTable<string, string> (str_hash, str_equal);
        known = new HashTable<string, Files.File> (str_hash, str_equal);
        pending = new HashTable<string, Files.File> (str_hash, str_equal);

        load_roots ();
        var config = GLib.File.new_build_filename (Environment.get_user_config_dir (), "elementary-drive");
        try {
            monitor = config.monitor_directory (FileMonitorFlags.WATCH_MOVES, null);
            monitor.changed.connect ((file, other, event) => {
                if (file.get_basename () == "sidebar.ini" ||
                    (other != null && other.get_basename () == "sidebar.ini")) {
                    config_changed ();
                }
            });
        } catch (Error e) {
            debug ("Elementary Drive plugin: %s", e.message);
        }

        Bus.watch_name (BusType.SESSION, BUS_NAME, BusNameWatcherFlags.NONE, on_appeared, on_vanished);
    }

    private void on_appeared (DBusConnection connection, string name, string owner) {
        app_running = true;
        Bus.get_proxy.begin<global::ElementaryDrive.Service> (
            BusType.SESSION, BUS_NAME, OBJECT_PATH, DBusProxyFlags.DO_NOT_AUTO_START, null,
            (obj, res) => {
                try {
                    service = Bus.get_proxy.end (res);
                    requery_all ();
                } catch (Error e) {
                    warning ("Elementary Drive plugin: %s", e.message);
                }
            }
        );
    }

    private void on_vanished (DBusConnection? connection, string name) {
        app_running = false;
        service = null;
        /* Without the app we cannot tell: remove every emblem. */
        known.foreach ((path, file) => set_state (path, file, ""));
        states.remove_all ();
    }

    private void config_changed () {
        if (config_id > 0) {
            Source.remove (config_id);
        }

        config_id = Timeout.add (300, () => {
            config_id = 0;
            load_roots ();
            requery_all ();
            return Source.REMOVE;
        });
    }

    private void load_roots () {
        string[] new_roots = {};
        var kf = new KeyFile ();
        try {
            kf.load_from_file (
                Path.build_filename (Environment.get_user_config_dir (), "elementary-drive", "sidebar.ini"),
                KeyFileFlags.NONE
            );
            if (kf.get_boolean ("Drive", "Connected")) {
                foreach (var r in kf.get_string_list ("Drive", "Roots")) {
                    if (r != "") {
                        new_roots += r.has_suffix ("/") ? r : r + "/";
                    }
                }
            }
        } catch (Error e) {
            /* Not set up. */
        }

        roots = new_roots;
    }

    private bool is_synced_path (string? path) {
        if (path == null) {
            return false;
        }

        foreach (unowned var root in roots) {
            if ((path + "/").has_prefix (root)) {
                return true;
            }
        }

        return false;
    }

    /* Strictly inside a synced folder (not the synced folder itself). */
    private bool is_inside (string? path) {
        if (path == null) {
            return false;
        }

        foreach (unowned var root in roots) {
            if (path.has_prefix (root) && path.length > root.length) {
                return true;
            }
        }

        return false;
    }

    public override void update_file_info (Files.File file) {
        if (roots.length == 0 || !file.location.is_native ()) {
            return;
        }

        var path = file.location.get_path ();
        if (!is_synced_path (path)) {
            return;
        }

        /* File clears emblems before calling plugins: put back the one we know. */
        var state = states.lookup (path);
        if (state != null && state != "") {
            file.add_emblem (EMBLEM_PREFIX + state);
        }

        if (known.size () > MAX_KNOWN) {
            known.remove_all ();
        }

        known.insert (path, file);
        if (app_running) {
            pending.insert (path, file);
            queue_flush ();
        }
    }

    private void requery_all () {
        if (!app_running) {
            return;
        }

        known.foreach ((path, file) => {
            if (is_synced_path (path)) {
                pending.insert (path, file);
            } else {
                set_state (path, file, "");
            }
        });
        queue_flush ();
    }

    private void queue_flush () {
        if (flush_id > 0) {
            return;
        }

        flush_id = Timeout.add (150, () => {
            flush_id = 0;
            flush.begin ();
            return Source.REMOVE;
        });
    }

    private async void flush () {
        if (service == null || pending.size () == 0) {
            return;
        }

        var batch = pending;
        pending = new HashTable<string, Files.File> (str_hash, str_equal);
        var paths = batch.get_keys_as_array ();
        string[] copy = {};
        foreach (unowned var p in paths) {
            copy += p;
        }

        try {
            var result = yield service.get_statuses (copy);
            for (int i = 0; i < copy.length && i < result.length; i++) {
                set_state (copy[i], batch.lookup (copy[i]), result[i]);
            }
        } catch (Error e) {
            debug ("Elementary Drive plugin: %s", e.message);
        }
    }

    private void set_state (string path, Files.File? file, string state) {
        var old = states.lookup (path) ?? "";
        if (state == "") {
            states.remove (path);
        } else {
            states.insert (path, state);
        }

        if (file == null || old == state) {
            return;
        }

        /* Swap our emblem, leaving File's own emblems (link, read-only…) alone. */
        var emblems = new List<string> ();
        uint count = 0;
        foreach (unowned var e in file.emblems_list) {
            if (!e.has_prefix (EMBLEM_PREFIX)) {
                emblems.append (e);
                count++;
            }
        }

        file.emblems_list = (owned) emblems;
        file.n_emblems = count;

        if (state != "") {
            file.add_emblem (EMBLEM_PREFIX + state); // also redraws
        } else if (file.directory != null) {
            var dir = Files.Directory.cache_lookup (file.directory);
            if (dir != null) {
                dir.icon_changed (file);
            }
        }
    }

    /* ------------------------------------------------------------ Context menu */

    public override void context_menu (Gtk.Widget widget, List<Files.File> files) {
        var menu = widget as Gtk.Menu;
        if (menu == null || roots.length == 0 || files == null) {
            return;
        }

        string[] paths = {};
        foreach (unowned var file in files) {
            var path = file.location.get_path ();
            if (!is_synced_path (path)) {
                return;
            }
            paths += path;
        }

        var submenu = new Gtk.Menu ();

        if (!app_running) {
            var open = new Gtk.MenuItem.with_label ("Apri Elementary Drive");
            open.activate.connect (launch_app);
            submenu.append (open);
        } else {
            var single = paths.length == 1;
            var inside = single && is_inside (paths[0]);

            var share = new Gtk.MenuItem.with_label ("Copia link di condivisione");
            share.sensitive = inside;
            share.activate.connect (() => copy_share_link.begin (paths[0]));
            submenu.append (share);

            var web = new Gtk.MenuItem.with_label ("Apri su Nextcloud");
            web.sensitive = single;
            web.activate.connect (() => {
                service.open_web.begin (paths[0], (obj, res) => {
                    try {
                        service.open_web.end (res);
                    } catch (Error e) {
                        show_error ("Impossibile aprire Nextcloud", e);
                    }
                });
            });
            submenu.append (web);

            submenu.append (new Gtk.SeparatorMenuItem ());

            var sync = new Gtk.MenuItem.with_label ("Sincronizza ora");
            sync.activate.connect (() => {
                service.sync_now.begin ((obj, res) => {
                    try {
                        service.sync_now.end (res);
                    } catch (Error e) {
                        debug ("Elementary Drive plugin: %s", e.message);
                    }
                });
            });
            submenu.append (sync);

            var exclude = new Gtk.MenuItem.with_label ("Escludi dalla sincronizzazione");
            exclude.sensitive = inside;
            exclude.activate.connect (() => {
                service.exclude.begin (paths[0], (obj, res) => {
                    try {
                        service.exclude.end (res);
                    } catch (Error e) {
                        show_error ("Impossibile escludere l'elemento", e);
                    }
                });
            });
            submenu.append (exclude);

            submenu.append (new Gtk.SeparatorMenuItem ());

            var show = new Gtk.MenuItem.with_label ("Apri Elementary Drive");
            show.activate.connect (() => {
                service.show_window.begin ((obj, res) => {
                    try {
                        service.show_window.end (res);
                    } catch (Error e) {
                        launch_app ();
                    }
                });
            });
            submenu.append (show);
        }

        var separator = new Gtk.SeparatorMenuItem ();
        var item = new Gtk.MenuItem.with_label ("Elementary Drive") {
            submenu = submenu
        };

        add_menuitem (menu, separator);
        add_menuitem (menu, item);
        submenu.show_all ();
    }

    private void add_menuitem (Gtk.Menu menu, Gtk.MenuItem menu_item) {
        menu.append (menu_item);
        menu_item.show ();
        plugins.menuitem_references.add (menu_item);
    }

    private async void copy_share_link (string path) {
        try {
            var url = yield service.share_link (path);
            var clipboard = Gtk.Clipboard.get_default (Gdk.Display.get_default ());
            clipboard.set_text (url, -1);
            var notification = new Notification ("Link copiato");
            notification.set_body ("Il link di condivisione di “%s” è negli appunti.".printf (Path.get_basename (path)));
            GLib.Application.get_default ().send_notification ("elementary-drive-share", notification);
        } catch (Error e) {
            show_error ("Impossibile creare il link di condivisione", e);
        }
    }

    private void launch_app () {
        try {
            var info = new DesktopAppInfo (BUS_NAME + ".desktop");
            if (info != null) {
                info.launch (null, null);
            }
        } catch (Error e) {
            warning ("Elementary Drive plugin: %s", e.message);
        }
    }

    private void show_error (string title, Error e) {
        var message = e.message;
        if (e is DBusError) {
            message = DBusError.strip_remote_error (e) ? e.message : message;
        }

        var dialog = new Granite.MessageDialog.with_image_from_icon_name (
            title, message, "dialog-error", Gtk.ButtonsType.CLOSE
        );
        dialog.transient_for = window as Gtk.Window;
        dialog.response.connect (() => dialog.destroy ());
        dialog.present ();
    }
}

public Files.Plugins.Base module_init () {
    return new Files.Plugins.ElementaryDrive ();
}
