# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 The Elementary Drive authors
#
# Elementary Drive extension for Nemo (Linux Mint), loaded by nemo-python:
#  - emblems that show the sync state of files inside synced folders;
#  - an "Elementary Drive" submenu in the context menu.
#
# Everything is asked to the Elementary Drive app over D-Bus, without ever
# starting it: when the app is not running there are no emblems and the menu
# only offers to open it.

import os
from urllib.parse import unquote, urlparse

import gi

gi.require_version("Nemo", "3.0")
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gio, GLib, GObject, Gtk, Nemo  # noqa: E402

BUS_NAME = "io.github.danielecamnasio.ElementaryDrive"
OBJECT_PATH = "/io/github/danielecamnasio/ElementaryDrive"
INTERFACE = "io.github.danielecamnasio.ElementaryDrive.Files"
EMBLEM_PREFIX = "elementary-drive-"  # Nemo adds "emblem-" in front
SIDEBAR_INI = os.path.join(GLib.get_user_config_dir(), "elementary-drive", "sidebar.ini")
MAX_KNOWN = 5000


def path_of(item):
    """Local path of a Nemo.FileInfo, or None for remote files."""
    if item.get_uri_scheme() != "file":
        return None
    return unquote(urlparse(item.get_uri()).path)


class ElementaryDriveExtension(GObject.GObject, Nemo.InfoProvider, Nemo.MenuProvider):
    def __init__(self):
        super().__init__()
        self.roots = []
        self.states = {}  # path -> last state from the app
        self.known = {}  # path -> Nemo.FileInfo seen on screen
        self.pending = {}
        self.flush_id = 0
        self.config_id = 0
        self.app_running = False
        self.bus = None

        self.load_roots()
        config_dir = Gio.File.new_for_path(os.path.dirname(SIDEBAR_INI))
        try:
            self.monitor = config_dir.monitor_directory(Gio.FileMonitorFlags.WATCH_MOVES, None)
            self.monitor.connect("changed", self.on_config_changed)
        except GLib.Error:
            self.monitor = None

        Gio.bus_watch_name(
            Gio.BusType.SESSION,
            BUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            self.on_appeared,
            self.on_vanished,
        )

    # ------------------------------------------------------------ app state

    def on_appeared(self, connection, name, owner):
        self.bus = connection
        self.app_running = True
        self.requery_all()

    def on_vanished(self, connection, name):
        self.app_running = False
        self.bus = None
        # Without the app we cannot tell: remove every emblem.
        changed = [p for p in self.states if p in self.known]
        self.states.clear()
        for path in changed:
            self.known[path].invalidate_extension_info()

    def on_config_changed(self, monitor, file, other, event):
        names = {file.get_basename(), other.get_basename() if other else None}
        if "sidebar.ini" not in names:
            return
        if self.config_id:
            GLib.source_remove(self.config_id)
        self.config_id = GLib.timeout_add(300, self.reload_config)

    def reload_config(self):
        self.config_id = 0
        self.load_roots()
        self.requery_all()
        return GLib.SOURCE_REMOVE

    def load_roots(self):
        roots = []
        kf = GLib.KeyFile()
        try:
            kf.load_from_file(SIDEBAR_INI, GLib.KeyFileFlags.NONE)
            if kf.get_boolean("Drive", "Connected"):
                roots = [r.rstrip("/") + "/" for r in kf.get_string_list("Drive", "Roots") if r]
        except GLib.Error:
            pass
        self.roots = roots

    def is_synced(self, path):
        return path is not None and any((path + "/").startswith(r) for r in self.roots)

    def is_inside(self, path):
        return path is not None and any(path.startswith(r) and len(path) > len(r) for r in self.roots)

    def call(self, method, args, callback=None):
        if self.bus is None:
            return
        self.bus.call(
            BUS_NAME,
            OBJECT_PATH,
            INTERFACE,
            method,
            args,
            None,
            Gio.DBusCallFlags.NO_AUTO_START,
            60000 if method == "ShareLink" else 10000,
            None,
            self.on_reply,
            (method, callback),
        )

    def on_reply(self, bus, result, data):
        method, callback = data
        try:
            value = bus.call_finish(result)
            error = None
        except GLib.Error as e:
            value = None
            error = e.message
            if error.startswith("GDBus.Error:"):
                error = error.split(": ", 1)[-1]
        if callback:
            callback(value, error)
        elif error:
            print("Elementary Drive:", method, error)

    # ------------------------------------------------------------- emblems

    def update_file_info(self, item):
        if not self.roots:
            return
        path = path_of(item)
        if not self.is_synced(path):
            return
        state = self.states.get(path)
        if state:
            item.add_emblem(EMBLEM_PREFIX + state)
        if len(self.known) > MAX_KNOWN:
            self.known.clear()
        self.known[path] = item
        if self.app_running:
            self.pending[path] = item
            self.queue_flush()

    def requery_all(self):
        if not self.app_running:
            return
        for path, item in list(self.known.items()):
            if self.is_synced(path):
                self.pending[path] = item
            elif self.states.pop(path, None):
                item.invalidate_extension_info()
        self.queue_flush()

    def queue_flush(self):
        if not self.flush_id:
            self.flush_id = GLib.timeout_add(150, self.flush)

    def flush(self):
        self.flush_id = 0
        batch, self.pending = self.pending, {}
        paths = list(batch)
        if paths:
            self.call(
                "GetStatuses",
                GLib.Variant("(as)", (paths,)),
                lambda value, error: self.on_statuses(paths, batch, value, error),
            )
        return GLib.SOURCE_REMOVE

    def on_statuses(self, paths, batch, value, error):
        if error or value is None:
            return
        for path, state in zip(paths, value.unpack()[0]):
            old = self.states.get(path, "")
            if state:
                self.states[path] = state
            else:
                self.states.pop(path, None)
            if state != old:
                # Nemo asks again and update_file_info puts the new emblem.
                batch[path].invalidate_extension_info()

    # -------------------------------------------------------- context menu

    def get_file_items(self, window, files):
        if not self.roots or not files:
            return []
        paths = [path_of(f) for f in files]
        if not all(self.is_synced(p) for p in paths):
            return []

        top = Nemo.MenuItem(name="ElementaryDrive::Menu", label="Elementary Drive", tip="", icon=BUS_NAME)
        submenu = Nemo.Menu()
        top.set_submenu(submenu)

        def item(name, label, callback, sensitive=True):
            entry = Nemo.MenuItem(name="ElementaryDrive::" + name, label=label, tip="", icon=None)
            entry.set_property("sensitive", sensitive)
            entry.connect("activate", lambda *_: callback())
            submenu.append_item(entry)

        if not self.app_running:
            item("Open", "Apri Elementary Drive", self.launch_app)
            return [top]

        single = len(paths) == 1
        inside = single and self.is_inside(paths[0])
        first = paths[0]
        item("Share", "Copia link di condivisione", lambda: self.share(window, first), inside)
        item(
            "Web",
            "Apri su Nextcloud",
            lambda: self.call(
                "OpenWeb",
                GLib.Variant("(s)", (first,)),
                lambda v, e: e and self.error(window, "Impossibile aprire Nextcloud", e),
            ),
            single,
        )
        submenu.append_item(Nemo.MenuItem.new_separator("ElementaryDrive::Sep1"))
        item("Sync", "Sincronizza ora", lambda: self.call("SyncNow", None))
        item(
            "Exclude",
            "Escludi dalla sincronizzazione",
            lambda: self.call(
                "Exclude",
                GLib.Variant("(s)", (first,)),
                lambda v, e: e and self.error(window, "Impossibile escludere l'elemento", e),
            ),
            inside,
        )
        submenu.append_item(Nemo.MenuItem.new_separator("ElementaryDrive::Sep2"))
        item(
            "Show",
            "Apri Elementary Drive",
            lambda: self.call("ShowWindow", None, lambda v, e: e and self.launch_app()),
        )
        return [top]

    def get_background_items(self, window, folder):
        return []

    def share(self, window, path):
        def done(value, error):
            if error:
                self.error(window, "Impossibile creare il link di condivisione", error)
                return
            url = value.unpack()[0]
            Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).set_text(url, -1)
            dialog = Gtk.MessageDialog(
                transient_for=window,
                modal=True,
                message_type=Gtk.MessageType.INFO,
                buttons=Gtk.ButtonsType.CLOSE,
                text="Link copiato",
            )
            dialog.format_secondary_text(
                "Il link di condivisione di “%s” è negli appunti." % os.path.basename(path)
            )
            dialog.connect("response", lambda d, r: d.destroy())
            dialog.present()

        self.call("ShareLink", GLib.Variant("(s)", (path,)), done)

    def launch_app(self):
        info = Gio.DesktopAppInfo.new(BUS_NAME + ".desktop")
        if info:
            info.launch([], None)

    def error(self, window, title, message):
        dialog = Gtk.MessageDialog(
            transient_for=window,
            modal=True,
            message_type=Gtk.MessageType.ERROR,
            buttons=Gtk.ButtonsType.CLOSE,
            text=title,
        )
        dialog.format_secondary_text(message)
        dialog.connect("response", lambda d, r: d.destroy())
        dialog.present()
