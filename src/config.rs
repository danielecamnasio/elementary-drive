//! Settings kept on disk (JSON) and the app password kept in the system
//! keyring (libsecret).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "io.github.danielecamnasio.Drive";
pub const APP_NAME: &str = "Drive";
/// Name of the per-folder file with exclusion patterns (one glob per line).
pub const EXCLUDE_FILE: &str = ".sync-exclude.lst";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Account {
    pub server: String,
    pub login_name: String,
    pub user_id: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
}

impl Account {
    /// "mario@cloud.example.org", shown under the account name.
    pub fn address(&self) -> String {
        let host = url::Url::parse(&self.server)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| self.server.clone());
        format!("{}@{}", self.login_name, host)
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.server)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| self.server.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Folder {
    /// Stable id, also used for the state file and the File sidebar entry.
    pub id: String,
    /// Name shown in the app and in the File sidebar ("Drive" by default).
    pub name: String,
    /// Absolute local path.
    pub local: PathBuf,
    /// Remote path relative to the user's root, without leading slash
    /// ("" = the whole Nextcloud).
    pub remote: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Skip hidden and temporary files.
    #[serde(default = "yes")]
    pub skip_hidden: bool,
}

fn yes() -> bool {
    true
}

impl Folder {
    pub fn remote_display(&self) -> String {
        match self.remote.trim_matches('/') {
            "" => "tutto Nextcloud".into(),
            r => format!("Nextcloud/{r}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    pub account: Option<Account>,
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Minutes between automatic checks.
    #[serde(default = "default_interval")]
    pub interval_minutes: u32,
    #[serde(default)]
    pub paused: bool,
    /// Put the synced folders in the file manager's bookmarks; None = the
    /// default of the desktop (yes, except on elementary OS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<bool>,
}

fn default_interval() -> u32 {
    5
}

impl Default for Config {
    fn default() -> Self {
        Self {
            account: None,
            folders: vec![],
            interval_minutes: default_interval(),
            paused: false,
            bookmark: None,
        }
    }
}

pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("drive")
}

pub fn data_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("drive")
}

pub fn state_path(folder_id: &str) -> PathBuf {
    data_dir().join("state").join(format!("{folder_id}.json"))
}

impl Config {
    pub fn show_bookmark(&self) -> bool {
        self.bookmark
            .unwrap_or_else(|| crate::desktop::FileManager::detect().bookmark_by_default())
    }

    pub fn load() -> Self {
        let path = config_dir().join("config.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            write_atomic(&dir.join("config.json"), json.as_bytes());
        }
    }

    pub fn new_folder_id(&self) -> String {
        let mut n = self.folders.len();
        loop {
            let id = format!("folder{n}");
            if !self.folders.iter().any(|f| f.id == id) {
                return id;
            }
            n += 1;
        }
    }

    /// The folder pair a local path belongs to, if any.
    pub fn folder_for_path(&self, path: &Path) -> Option<&Folder> {
        self.folders
            .iter()
            .filter(|f| path.starts_with(&f.local))
            .max_by_key(|f| f.local.as_os_str().len())
    }
}

pub fn write_atomic(path: &Path, data: &[u8]) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

// ------------------------------------------------------------------ keyring

fn schema() -> libsecret::Schema {
    schema_named(APP_ID)
}

fn schema_named(name: &str) -> libsecret::Schema {
    let mut attrs = HashMap::new();
    attrs.insert("server", libsecret::SchemaAttributeType::String);
    attrs.insert("user", libsecret::SchemaAttributeType::String);
    libsecret::Schema::new(name, libsecret::SchemaFlags::NONE, attrs)
}

pub fn store_password(account: &Account, password: &str) -> Result<(), String> {
    let mut attrs = HashMap::new();
    attrs.insert("server", account.server.as_str());
    attrs.insert("user", account.login_name.as_str());
    libsecret::password_store_sync(
        Some(&schema()),
        attrs,
        Some(libsecret::COLLECTION_DEFAULT),
        &format!("{APP_NAME}: {}", account.address()),
        password,
        gtk::gio::Cancellable::NONE,
    )
    .map_err(|e| e.to_string())
}

pub fn lookup_password(account: &Account) -> Option<String> {
    let mut attrs = HashMap::new();
    attrs.insert("server", account.server.as_str());
    attrs.insert("user", account.login_name.as_str());
    let found = libsecret::password_lookup_sync(
        Some(&schema()),
        attrs.clone(),
        gtk::gio::Cancellable::NONE,
    )
    .ok()
    .flatten()
    .map(|s| s.to_string());
    if found.is_some() {
        return found;
    }
    // Saved before the app was renamed: move it under the new name.
    let old = schema_named(crate::desktop::OLD_APP_ID);
    let pw =
        libsecret::password_lookup_sync(Some(&old), attrs.clone(), gtk::gio::Cancellable::NONE)
            .ok()
            .flatten()
            .map(|s| s.to_string())?;
    if store_password(account, &pw).is_ok() {
        let _ = libsecret::password_clear_sync(Some(&old), attrs, gtk::gio::Cancellable::NONE);
    }
    Some(pw)
}

pub fn clear_password(account: &Account) {
    let mut attrs = HashMap::new();
    attrs.insert("server", account.server.as_str());
    attrs.insert("user", account.login_name.as_str());
    let _ = libsecret::password_clear_sync(Some(&schema()), attrs, gtk::gio::Cancellable::NONE);
}

/// Replace the home directory with "~" for display.
pub fn fmt_home(path: &Path) -> String {
    let home = gtk::glib::home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}
