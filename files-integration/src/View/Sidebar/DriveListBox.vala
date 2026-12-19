/*
 * SPDX-License-Identifier: GPL-2.0+
 * SPDX-FileCopyrightText: 2026 The Elementary Drive authors
 *
 * The "Drive" section of the sidebar: the folders that Elementary Drive keeps
 * in sync with Nextcloud, shown as a tree that expands like in a file chooser.
 *
 * Elementary Drive describes what to show in ~/.config/elementary-drive/sidebar.ini:
 *
 *   [Drive]
 *   Roots=/home/me/Drive;
 *   Names=Drive;
 *   State=idle|syncing|error|paused
 *   Connected=true
 *
 * With a single root its subfolders are listed directly under "Drive"; with
 * several roots each root is a top level row.
 */

public class Sidebar.DriveListBox : Gtk.Box {
    public const string APP_BUS_NAME = "io.github.danielecamnasio.ElementaryDrive";

    public Files.SidebarInterface sidebar { get; construct; }

    /* True when Elementary Drive is set up and has at least one folder. */
    public bool available { get; private set; default = false; }
    /* "idle", "syncing", "error" or "paused"; "idle" when the app is not running. */
    public string state { get; private set; default = "idle"; }

    private Gtk.ListBox list_box;
    private FileMonitor? config_monitor = null;
    private uint reload_id = 0;
    private bool app_running = false;
    private string file_state = "idle";
    private string[] roots = {};
    private string[] names = {};

    public DriveListBox (Files.SidebarInterface sidebar) {
        Object (sidebar: sidebar, orientation: Gtk.Orientation.VERTICAL);
    }

    construct {
        list_box = new Gtk.ListBox () {
            hexpand = true,
            selection_mode = Gtk.SelectionMode.SINGLE
        };
        add (list_box);

        list_box.row_activated.connect ((row) => {
            var tree_row = row as DriveTreeRow;
            if (tree_row != null) {
                sidebar.path_change_request (tree_row.location.get_uri (), Files.OpenFlag.DEFAULT);
            }
        });

        var config_file = config_path ();
        try {
            /* Watch the directory: Elementary Drive replaces the file atomically. */
            config_monitor = config_file.get_parent ().monitor_directory (FileMonitorFlags.WATCH_MOVES, null);
            config_monitor.changed.connect ((file, other, event) => {
                if (file.get_basename () == "sidebar.ini" ||
                    (other != null && other.get_basename () == "sidebar.ini")) {
                    queue_reload ();
                }
            });
        } catch (Error e) {
            debug ("Elementary Drive: cannot watch %s: %s", config_file.get_path (), e.message);
        }

        Bus.watch_name (BusType.SESSION, APP_BUS_NAME, BusNameWatcherFlags.NONE,
            () => { app_running = true; update_state (); },
            () => { app_running = false; update_state (); }
        );

        load ();
    }

    public static File config_path () {
        return File.new_build_filename (Environment.get_user_config_dir (), "elementary-drive", "sidebar.ini");
    }

    private void queue_reload () {
        if (reload_id > 0) {
            Source.remove (reload_id);
        }

        reload_id = Timeout.add (250, () => {
            reload_id = 0;
            load ();
            return Source.REMOVE;
        });
    }

    private void update_state () {
        var new_state = app_running ? file_state : "idle";
        if (new_state != state) {
            state = new_state;
        }
    }

    private void load () {
        string[] new_roots = {};
        string[] new_names = {};
        bool connected = false;
        file_state = "idle";

        var kf = new KeyFile ();
        try {
            kf.load_from_file (config_path ().get_path (), KeyFileFlags.NONE);
            connected = kf.get_boolean ("Drive", "Connected");
            file_state = kf.get_string ("Drive", "State");
            var r = kf.get_string_list ("Drive", "Roots");
            string[] n = {};
            try {
                n = kf.get_string_list ("Drive", "Names");
            } catch (Error e) {}

            for (int i = 0; i < r.length; i++) {
                if (r[i] == "" || !FileUtils.test (r[i], FileTest.IS_DIR)) {
                    continue;
                }

                new_roots += r[i];
                new_names += i < n.length && n[i] != "" ? n[i] : Path.get_basename (r[i]);
            }
        } catch (Error e) {
            /* No file: Elementary Drive is not set up. */
        }

        update_state ();

        if (!connected) {
            new_roots = {};
            new_names = {};
        }

        var changed = new_roots.length != roots.length;
        for (int i = 0; !changed && i < new_roots.length; i++) {
            changed = new_roots[i] != roots[i] || new_names[i] != names[i];
        }

        roots = new_roots;
        names = new_names;
        available = roots.length > 0;

        if (changed) {
            rebuild ();
        } else {
            refresh_open_rows ();
        }
    }

    private void rebuild () {
        foreach (var child in list_box.get_children ()) {
            list_box.remove (child);
        }

        if (roots.length == 1) {
            DriveTreeRow.list_children.begin (File.new_for_path (roots[0]), null, (obj, res) => {
                var children = DriveTreeRow.list_children.end (res);
                foreach (var child in children) {
                    list_box.add (new DriveTreeRow (this, child, child.get_basename (), 0));
                }
            });
        } else {
            for (int i = 0; i < roots.length; i++) {
                list_box.add (new DriveTreeRow (this, File.new_for_path (roots[i]), names[i], 0));
            }
        }
    }

    /* Re-read the expanded folders, e.g. after a sync brought new folders. */
    private void refresh_open_rows () {
        if (roots.length == 1) {
            var existing = new GenericSet<string> (str_hash, str_equal);
            foreach (var child in list_box.get_children ()) {
                var row = (DriveTreeRow) child;
                if (row.depth == 0) {
                    existing.add (row.location.get_path ());
                }
            }

            DriveTreeRow.list_children.begin (File.new_for_path (roots[0]), null, (obj, res) => {
                var children = DriveTreeRow.list_children.end (res);
                var count = 0;
                foreach (var c in children) {
                    count++;
                    if (!existing.contains (c.get_path ())) {
                        count = -1;
                        break;
                    }
                }

                if (count != existing.length) {
                    rebuild ();
                }
            });
        }

        foreach (var child in list_box.get_children ()) {
            ((DriveTreeRow) child).refresh ();
        }
    }

    internal void insert_after (DriveTreeRow parent, DriveTreeRow row, int offset) {
        list_box.insert (row, parent.get_index () + 1 + offset);
    }

    internal void remove_descendants (DriveTreeRow parent) {
        var index = parent.get_index () + 1;
        Gtk.ListBoxRow? next;
        while ((next = list_box.get_row_at_index (index)) != null && ((DriveTreeRow) next).depth > parent.depth) {
            ((DriveTreeRow) next).stop_monitor ();
            list_box.remove (next);
        }
    }

    public bool select_uri (string uri) {
        list_box.unselect_all ();
        foreach (var child in list_box.get_children ()) {
            if (((DriveTreeRow) child).location.get_uri () == uri) {
                list_box.select_row ((Gtk.ListBoxRow) child);
                return true;
            }
        }

        return false;
    }

    public new void grab_focus () {
        list_box.grab_focus ();
    }
}

public class Sidebar.DriveTreeRow : Gtk.ListBoxRow {
    private const int INDENT = 16;
    private const string CSS = """
        .drive-row-arrow {
            min-height: 0;
            min-width: 0;
            padding: 0 2px;
            margin: 0;
            border: none;
            box-shadow: none;
            background: none;
        }
    """;
    private static Gtk.CssProvider arrow_provider;

    public unowned DriveListBox owner { get; construct; }
    public File location { get; construct; }
    public string display_name { get; construct; }
    public int depth { get; construct; }

    private bool expanded = false;
    private Gtk.Button arrow;
    private Gtk.Image arrow_image;
    private FileMonitor? monitor = null;
    private uint refresh_id = 0;

    public DriveTreeRow (DriveListBox owner, File location, string display_name, int depth) {
        Object (owner: owner, location: location, display_name: display_name, depth: depth);
    }

    static construct {
        arrow_provider = new Gtk.CssProvider ();
        try {
            arrow_provider.load_from_data (CSS);
        } catch (Error e) {
            warning ("Elementary Drive: %s", e.message);
        }
    }

    construct {
        arrow_image = new Gtk.Image.from_icon_name ("pan-end-symbolic", Gtk.IconSize.MENU);
        arrow = new Gtk.Button () {
            image = arrow_image,
            relief = Gtk.ReliefStyle.NONE,
            focus_on_click = false,
            can_focus = false,
            valign = Gtk.Align.CENTER,
            tooltip_text = _("Expand")
        };
        arrow.get_style_context ().add_class ("flat");
        arrow.get_style_context ().add_class ("drive-row-arrow");
        arrow.get_style_context ().add_provider (arrow_provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
        /* Keep the space so that names line up, but show the arrow only when there are subfolders. */
        arrow.opacity = 0;
        arrow.sensitive = false;
        arrow.clicked.connect (toggle);

        var icon = new Gtk.Image.from_gicon (folder_icon (), Gtk.IconSize.MENU);

        var label = new Gtk.Label (display_name) {
            xalign = 0.0f,
            hexpand = true,
            ellipsize = Pango.EllipsizeMode.END
        };

        var box = new Gtk.Box (Gtk.Orientation.HORIZONTAL, 4) {
            margin_start = depth * INDENT
        };
        box.add (arrow);
        box.add (icon);
        box.add (label);

        tooltip_text = location.get_path ();
        selectable = true;
        add (box);
        show_all ();

        var keys = new Gtk.EventControllerKey (this);
        keys.key_pressed.connect ((keyval, keycode, mods) => {
            if (keyval == Gdk.Key.Right || keyval == Gdk.Key.plus || keyval == Gdk.Key.KP_Add) {
                if (!expanded && arrow.sensitive) {
                    toggle ();
                }
                return true;
            } else if (keyval == Gdk.Key.Left || keyval == Gdk.Key.minus || keyval == Gdk.Key.KP_Subtract) {
                if (expanded) {
                    toggle ();
                }
                return true;
            }
            return false;
        });

        var clicks = new Gtk.GestureMultiPress (this) {
            button = Gdk.BUTTON_MIDDLE
        };
        clicks.released.connect (() => {
            owner.sidebar.path_change_request (location.get_uri (), Files.OpenFlag.NEW_TAB);
        });

        check_has_children ();
    }

    private Icon folder_icon () {
        var home = Environment.get_home_dir ();
        if (location.get_path () == Path.build_filename (home, "Drive")) {
            return new ThemedIcon ("folder-remote");
        }

        return new ThemedIcon.from_names ({"folder", "folder-symbolic"});
    }

    private void check_has_children () {
        list_children.begin (location, 1, (obj, res) => {
            var has = list_children.end (res).length () > 0;
            arrow.opacity = has ? 1 : 0;
            arrow.sensitive = has;
            if (!has && expanded) {
                toggle ();
            }
        });
    }

    private void toggle () {
        expanded = !expanded;
        arrow_image.icon_name = expanded ? "pan-down-symbolic" : "pan-end-symbolic";
        arrow.tooltip_text = expanded ? _("Collapse") : _("Expand");

        if (expanded) {
            fill ();
            start_monitor ();
        } else {
            stop_monitor ();
            owner.remove_descendants (this);
        }
    }

    private void fill () {
        list_children.begin (location, null, (obj, res) => {
            if (!expanded) {
                return;
            }

            owner.remove_descendants (this);
            int i = 0;
            foreach (var child in list_children.end (res)) {
                owner.insert_after (this, new DriveTreeRow (owner, child, child.get_basename (), depth + 1), i++);
            }
        });
    }

    private void start_monitor () {
        if (monitor != null) {
            return;
        }

        try {
            monitor = location.monitor_directory (FileMonitorFlags.WATCH_MOVES, null);
            monitor.changed.connect ((file, other, event) => {
                switch (event) {
                    case FileMonitorEvent.CREATED:
                    case FileMonitorEvent.DELETED:
                    case FileMonitorEvent.MOVED_IN:
                    case FileMonitorEvent.MOVED_OUT:
                    case FileMonitorEvent.RENAMED:
                        refresh ();
                        break;
                    default:
                        break;
                }
            });
        } catch (Error e) {
            debug ("Elementary Drive: cannot watch %s: %s", location.get_path (), e.message);
        }
    }

    internal void stop_monitor () {
        if (monitor != null) {
            monitor.cancel ();
            monitor = null;
        }

        if (refresh_id > 0) {
            Source.remove (refresh_id);
            refresh_id = 0;
        }
    }

    /* Throttled: re-check the arrow and, when open, the list of subfolders. */
    public void refresh () {
        if (refresh_id > 0) {
            return;
        }

        refresh_id = Timeout.add (300, () => {
            refresh_id = 0;
            check_has_children ();
            if (expanded) {
                fill ();
            }
            return Source.REMOVE;
        });
    }

    /* Visible subfolders of @dir sorted by name; at most @limit when given. */
    public static async List<File> list_children (File dir, int? limit = null) {
        var result = new List<File> ();
        var names = new GenericArray<string> ();
        try {
            var enumerator = yield dir.enumerate_children_async (
                FileAttribute.STANDARD_NAME + "," + FileAttribute.STANDARD_TYPE + "," +
                FileAttribute.STANDARD_IS_HIDDEN + "," + FileAttribute.STANDARD_IS_BACKUP,
                FileQueryInfoFlags.NONE, Priority.LOW, null
            );

            while (true) {
                var infos = yield enumerator.next_files_async (64, Priority.LOW, null);
                if (infos == null) {
                    break;
                }

                foreach (var info in infos) {
                    if (info.get_file_type () != FileType.DIRECTORY || info.get_is_hidden () || info.get_is_backup ()) {
                        continue;
                    }

                    var name = info.get_name ();
                    /* Temporary files of Elementary Drive. */
                    if (name.has_prefix (".~ed-")) {
                        continue;
                    }

                    names.add (name);
                    if (limit != null && names.length >= limit) {
                        break;
                    }
                }

                if (limit != null && names.length >= limit) {
                    break;
                }
            }
        } catch (Error e) {
            debug ("Elementary Drive: cannot list %s: %s", dir.get_uri (), e.message);
        }

        names.sort ((a, b) => {
            return a.collate_key_for_filename ().collate (b.collate_key_for_filename ());
        });

        foreach (var name in names) {
            result.append (dir.get_child (name));
        }

        return result;
    }
}
