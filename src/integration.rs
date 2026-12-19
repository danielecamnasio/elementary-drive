//! Integration with the File app (io.elementary.files):
//!
//! * `sidebar.ini` tells File's "Drive" sidebar section which folders to show
//!   as a tree and whether a sync is running (File watches the file).
//! * A small D-Bus interface lets File's Elementary Drive plugin ask for the
//!   status of files (emblems) and run the actions of its context menu.
//! * A switch decides whether File shows its "Network" section (only in the
//!   File build that ships with Elementary Drive).

use crate::config::{self, Config};
use crate::sync::SharedStatus;
use gtk::gio;

use gtk::glib;
use std::path::PathBuf;

pub const OBJECT_PATH: &str = "/io/github/danielecamnasio/ElementaryDrive";
pub const INTERFACE: &str = "io.github.danielecamnasio.ElementaryDrive.Files";

const XML: &str = r#"<node>
  <interface name="io.github.danielecamnasio.ElementaryDrive.Files">
    <method name="GetStatuses">
      <arg type="as" name="paths" direction="in"/>
      <arg type="as" name="states" direction="out"/>
    </method>
    <method name="GetRoots">
      <arg type="as" name="roots" direction="out"/>
    </method>
    <method name="SyncNow"/>
    <method name="ShowWindow"/>
    <method name="OpenWeb">
      <arg type="s" name="path" direction="in"/>
    </method>
    <method name="ShareLink">
      <arg type="s" name="path" direction="in"/>
      <arg type="s" name="url" direction="out"/>
    </method>
    <method name="Exclude">
      <arg type="s" name="path" direction="in"/>
    </method>
  </interface>
</node>"#;

/// What the D-Bus handlers need from the application.
pub trait Host: 'static {
    fn status(&self) -> SharedStatus;
    fn sync_now(&self);
    fn show_window(&self);
    fn open_web(&self, path: PathBuf);
    /// Create a share link; the callback receives the URL or an error.
    fn share_link(&self, path: PathBuf, done: Box<dyn FnOnce(Result<String, String>)>);
    fn exclude(&self, path: PathBuf) -> Result<(), String>;
}

pub fn register<H: Host>(
    connection: &gio::DBusConnection,
    host: std::rc::Rc<H>,
) -> Option<gio::RegistrationId> {
    let node = gio::DBusNodeInfo::for_xml(XML).ok()?;
    let iface = node.lookup_interface(INTERFACE)?;
    connection
        .register_object(OBJECT_PATH, &iface)
        .method_call(
            move |_conn, _sender, _path, _iface, method, params, invocation| match method {
                "GetStatuses" => {
                    let paths: Vec<String> = params.child_value(0).get().unwrap_or_default();
                    let status = host.status();
                    let st = status.read().unwrap();
                    let out: Vec<String> = paths
                        .iter()
                        .map(|p| st.query(std::path::Path::new(p)).to_string())
                        .collect();
                    invocation.return_value(Some(&(out,).into()));
                }
                "GetRoots" => {
                    let status = host.status();
                    let roots: Vec<String> = status
                        .read()
                        .unwrap()
                        .roots()
                        .iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect();
                    invocation.return_value(Some(&(roots,).into()));
                }
                "SyncNow" => {
                    host.sync_now();
                    invocation.return_value(None);
                }
                "ShowWindow" => {
                    host.show_window();
                    invocation.return_value(None);
                }
                "OpenWeb" => {
                    let (path,): (String,) = params.get().unwrap_or_default();
                    host.open_web(PathBuf::from(path));
                    invocation.return_value(None);
                }
                "Exclude" => {
                    let (path,): (String,) = params.get().unwrap_or_default();
                    match host.exclude(PathBuf::from(path)) {
                        Ok(()) => invocation.return_value(None),
                        Err(e) => invocation.return_error(gio::IOErrorEnum::Failed, &e),
                    }
                }
                "ShareLink" => {
                    let (path,): (String,) = params.get().unwrap_or_default();
                    host.share_link(
                        PathBuf::from(path),
                        Box::new(move |res| match res {
                            Ok(url) => invocation.return_value(Some(&(url,).into())),
                            Err(e) => invocation.return_error(gio::IOErrorEnum::Failed, &e),
                        }),
                    );
                }
                _ => invocation.return_error(gio::IOErrorEnum::NotSupported, "Metodo sconosciuto"),
            },
        )
        .build()
        .ok()
}

/// Overall state shown next to "Drive" in File's sidebar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SidebarState {
    Idle,
    Syncing,
    Error,
    Paused,
}

/// Write the file File's "Drive" section reads.
pub fn write_sidebar(config: &Config, state: SidebarState) {
    let kf = glib::KeyFile::new();
    let folders: Vec<_> = config.folders.iter().filter(|f| f.enabled).collect();
    let roots: Vec<String> = folders
        .iter()
        .map(|f| f.local.to_string_lossy().to_string())
        .collect();
    let names: Vec<String> = folders.iter().map(|f| f.name.clone()).collect();
    // GKeyFile list syntax: items separated by ';', with ';' escaped.
    let list = |items: &[String]| {
        items
            .iter()
            .map(|s| format!("{};", s.replace('\\', "\\\\").replace(';', "\\;")))
            .collect::<String>()
    };
    kf.set_value("Drive", "Roots", &list(&roots));
    kf.set_value("Drive", "Names", &list(&names));
    kf.set_string(
        "Drive",
        "State",
        match state {
            SidebarState::Idle => "idle",
            SidebarState::Syncing => "syncing",
            SidebarState::Error => "error",
            SidebarState::Paused => "paused",
        },
    );
    kf.set_boolean("Drive", "Connected", config.account.is_some());
    let dir = config::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("sidebar.ini");
    let new = kf.to_data().to_string();
    // Only touch the file when something changed: File reloads on every write.
    if std::fs::read_to_string(&path).ok().as_deref() != Some(new.as_str()) {
        config::write_atomic(&path, new.as_bytes());
    }
}

// ------------------------------------------------- File's sidebar sections

const FILES_SCHEMA: &str = "io.elementary.files.preferences";
pub const KEY_SHOW_NETWORK: &str = "sidebar-show-network";

/// File's settings, only when the File build from Elementary Drive is
/// installed (the stock one has no such keys).
pub fn files_settings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    let schema = source.lookup(FILES_SCHEMA, true)?;
    if schema.has_key(KEY_SHOW_NETWORK) {
        Some(gio::Settings::new(FILES_SCHEMA))
    } else {
        None
    }
}

/// Start the app when the person logs in.
pub fn set_autostart(enabled: bool) {
    let dir = glib::user_config_dir().join("autostart");
    let path = dir.join(format!("{}.desktop", config::APP_ID));
    if enabled {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            &path,
            format!(
                "[Desktop Entry]\nType=Application\nName={}\nExec=elementary-drive --background\nIcon={}\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
                config::APP_NAME,
                config::APP_ID
            ),
        );
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn autostart_enabled() -> bool {
    glib::user_config_dir()
        .join("autostart")
        .join(format!("{}.desktop", config::APP_ID))
        .exists()
}
