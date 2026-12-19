//! Differences between desktops (elementary OS with File, Linux Mint with
//! Nemo, others) and between the .deb and the Flatpak build.

use crate::config::{self, Config};
use gtk::glib;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Names used before the app was renamed "Drive", only to move old settings.
pub const OLD_APP_ID: &str = "io.github.danielecamnasio.ElementaryDrive";
const OLD_DIR: &str = "elementary-drive";

/// Move settings, sync state and integration files left by the version
/// with the old name, so that an update keeps the account and the folders.
pub fn migrate_old_names() {
    for base in [glib::user_config_dir(), glib::user_data_dir()] {
        let old = base.join(OLD_DIR);
        let new = base.join("drive");
        if old.is_dir() && !new.exists() {
            let _ = std::fs::rename(&old, &new);
        }
    }
    if in_flatpak() {
        // Only sidebar.ini lived in the real ~/.config: the app writes a new one.
        let old = host_config_dir().join(OLD_DIR);
        let _ = std::fs::remove_file(old.join("sidebar.ini"));
        let _ = std::fs::remove_dir(old);
    }
    let old_autostart = host_config_dir()
        .join("autostart")
        .join(format!("{OLD_APP_ID}.desktop"));
    if old_autostart.exists() {
        let _ = std::fs::remove_file(old_autostart);
        set_autostart(true);
    }
    // Files the Flatpak copied into ~/.local/share with the old names.
    if in_flatpak() {
        let data = host_data_dir();
        let _ = std::fs::remove_file(data.join("nemo-python/extensions/elementary-drive.py"));
        for state in ["synced", "syncing", "error", "paused"] {
            let _ = std::fs::remove_file(
                data.join("icons/hicolor/scalable/emblems")
                    .join(format!("emblem-elementary-drive-{state}.svg")),
            );
        }
    }
}

/// True inside the Flatpak sandbox.
pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// The person's real ~/.config, also from inside Flatpak (where
/// XDG_CONFIG_HOME points into ~/.var/app). File, Nemo and the session read
/// their files from here.
pub fn host_config_dir() -> PathBuf {
    if in_flatpak() {
        std::env::var_os("HOST_XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| glib::home_dir().join(".config"))
    } else {
        glib::user_config_dir()
    }
}

/// The person's real ~/.local/share, also from inside Flatpak.
pub fn host_data_dir() -> PathBuf {
    if in_flatpak() {
        std::env::var_os("HOST_XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| glib::home_dir().join(".local/share"))
    } else {
        glib::user_data_dir()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileManager {
    /// io.elementary.files ("File"), elementary OS.
    Files,
    /// Nemo, Linux Mint / Cinnamon.
    Nemo,
    Other,
}

impl FileManager {
    pub fn detect() -> Self {
        Self::from_desktop(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
    }

    fn from_desktop(desktop: &str) -> Self {
        let desktop = desktop.to_lowercase();
        if desktop.contains("pantheon") {
            FileManager::Files
        } else if desktop.contains("cinnamon") {
            FileManager::Nemo
        } else {
            FileManager::Other
        }
    }

    /// The name people see, e.g. "Apri in File" / "Apri in Nemo".
    pub fn name(self) -> &'static str {
        match self {
            FileManager::Files => "File",
            FileManager::Nemo => "Nemo",
            FileManager::Other => "file manager",
        }
    }

    pub fn open_label(self) -> String {
        match self {
            FileManager::Other => "Apri cartella".into(),
            fm => format!("Apri in {}", fm.name()),
        }
    }

    /// Whether "Drive" goes in the bookmarks by default. With File the
    /// optional "File with the Drive section" shows a tree instead.
    pub fn bookmark_by_default(self) -> bool {
        self != FileManager::Files
    }
}

/// Whether the app should look like a Linux Mint XApp (title bar from the
/// window manager, menu bar, toolbar, Mint theme) instead of an elementary
/// app. DRIVE_LOOK=xapp|elementary forces one.
pub fn xapp_look() -> bool {
    match std::env::var("DRIVE_LOOK").as_deref() {
        Ok("xapp") => true,
        Ok("elementary") => false,
        _ => FileManager::detect() == FileManager::Nemo,
    }
}

// ------------------------------------------------------------ bookmarks

/// Bookmarks we added ourselves, so that we never touch the person's own.
fn added_path() -> PathBuf {
    config::data_dir().join("bookmarks-added")
}

fn bookmarks_path() -> PathBuf {
    host_config_dir().join("gtk-3.0").join("bookmarks")
}

fn uri_of(path: &Path) -> Option<String> {
    glib::filename_to_uri(path, None)
        .ok()
        .map(|u| u.to_string())
}

/// New content of the bookmarks file and the list of bookmarks that are ours.
/// `current`: the file now; `added`: bookmarks we added before; `wanted`:
/// (uri, name) that should be there.
fn merge_bookmarks(
    current: &str,
    added: &BTreeSet<String>,
    wanted: &[(String, String)],
) -> (String, BTreeSet<String>) {
    let mut lines: Vec<String> = Vec::new();
    let mut present: BTreeSet<String> = BTreeSet::new();
    let mut ours: BTreeSet<String> = BTreeSet::new();
    for line in current.lines() {
        let uri = line.split(' ').next().unwrap_or("").to_string();
        if added.contains(&uri) {
            // One of ours: keep it up to date or drop it.
            if let Some((u, name)) = wanted.iter().find(|(u, _)| *u == uri) {
                if present.insert(u.clone()) {
                    lines.push(format!("{u} {name}"));
                    ours.insert(u.clone());
                }
            }
        } else {
            // The person's own bookmark, even if it points to a synced folder.
            present.insert(uri);
            lines.push(line.to_string());
        }
    }
    for (uri, name) in wanted {
        if present.insert(uri.clone()) {
            lines.push(format!("{uri} {name}"));
            ours.insert(uri.clone());
        }
    }
    let mut new = lines.join("\n");
    if !new.is_empty() {
        new.push('\n');
    }
    (new, ours)
}

/// Keep a bookmark for each synced folder in ~/.config/gtk-3.0/bookmarks,
/// the list shared by Nemo, File and the file chooser.
pub fn sync_bookmarks(config: &Config) {
    let wanted: Vec<(String, String)> = if config.account.is_some() && config.show_bookmark() {
        config
            .folders
            .iter()
            .filter(|f| f.enabled)
            .filter_map(|f| uri_of(&f.local).map(|u| (u, f.name.clone())))
            .collect()
    } else {
        vec![]
    };
    let added: BTreeSet<String> = std::fs::read_to_string(added_path())
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    if wanted.is_empty() && added.is_empty() {
        return;
    }
    let current = std::fs::read_to_string(bookmarks_path()).unwrap_or_default();
    let (new, ours) = merge_bookmarks(&current, &added, &wanted);
    if new != current {
        let path = bookmarks_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        config::write_atomic(&path, new.as_bytes());
    }
    if ours != added {
        let list: String = ours.iter().map(|u| format!("{u}\n")).collect();
        let _ = std::fs::create_dir_all(config::data_dir());
        let _ = std::fs::write(added_path(), list);
    }
}

// -------------------------------------------- Nemo extension (Flatpak only)

const NEMO_EXTENSION: &str = include_str!("../nemo-integration/drive.py");
const EMBLEMS: [(&str, &str); 4] = [
    (
        "emblem-drive-synced.svg",
        include_str!("../data/emblems/emblem-drive-synced.svg"),
    ),
    (
        "emblem-drive-syncing.svg",
        include_str!("../data/emblems/emblem-drive-syncing.svg"),
    ),
    (
        "emblem-drive-error.svg",
        include_str!("../data/emblems/emblem-drive-error.svg"),
    ),
    (
        "emblem-drive-paused.svg",
        include_str!("../data/emblems/emblem-drive-paused.svg"),
    ),
];

fn write_if_changed(path: &Path, content: &str) {
    if std::fs::read_to_string(path).ok().as_deref() == Some(content) {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, content);
}

/// The .deb puts the Nemo extension and the emblems in /usr. A Flatpak
/// cannot, so it copies them to the person's ~/.local/share, where
/// nemo-python and the icon theme also look.
pub fn install_user_integration() {
    if !in_flatpak() {
        return;
    }
    let data = host_data_dir();
    write_if_changed(
        &data.join("nemo-python/extensions/drive.py"),
        NEMO_EXTENSION,
    );
    for (name, svg) in EMBLEMS {
        write_if_changed(&data.join("icons/hicolor/scalable/emblems").join(name), svg);
    }
    install_mint_icons(Path::new(MINT_ICONS_DIR), &data.join("icons/Mint-Y/apps"));
}

/// Where the Flatpak keeps the Mint-Y style icons (one PNG per size, named
/// like `48.png` or `48@2x.png`, matching the Mint-Y folder names).
const MINT_ICONS_DIR: &str = "/app/share/drive/mint-icons";

/// Copy the Mint-Y style app icon into `<apps>/<size>/<APP_ID>.png`. Mint's
/// own icon themes all inherit Mint-Y, so Linux Mint picks it up, and other
/// themes never look in that folder.
fn install_mint_icons(from: &Path, apps: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let (Some(size), Some("png")) = (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|s| s.to_str()),
        ) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let target = apps.join(size).join(format!("{}.png", config::APP_ID));
        if std::fs::read(&target).ok().as_deref() == Some(bytes.as_slice()) {
            continue;
        }
        if let Some(dir) = target.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&target, bytes);
    }
}

// ------------------------------------------------------------- autostart

fn autostart_path() -> PathBuf {
    host_config_dir()
        .join("autostart")
        .join(format!("{}.desktop", config::APP_ID))
}

/// Start the app when the person logs in.
pub fn set_autostart(enabled: bool) {
    let path = autostart_path();
    if enabled {
        let exec = if in_flatpak() {
            format!(
                "flatpak run --command=drive {} --background",
                config::APP_ID
            )
        } else {
            "drive --background".to_string()
        };
        write_if_changed(
            &path,
            &format!(
                "[Desktop Entry]\nType=Application\nName={}\nExec={exec}\nIcon={}\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
                config::APP_NAME,
                config::APP_ID
            ),
        );
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn autostart_enabled() -> bool {
    autostart_path().exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn mint_icons_go_in_size_folders() {
        let root = std::env::temp_dir().join(format!("drive-mint-test-{}", std::process::id()));
        let from = root.join("from");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("48.png"), b"a").unwrap();
        std::fs::write(from.join("48@2x.png"), b"b").unwrap();
        std::fs::write(from.join("README"), b"x").unwrap();
        let apps = root.join("apps");
        install_mint_icons(&from, &apps);
        let name = format!("{}.png", config::APP_ID);
        assert_eq!(std::fs::read(apps.join("48").join(&name)).unwrap(), b"a");
        assert_eq!(std::fs::read(apps.join("48@2x").join(&name)).unwrap(), b"b");
        assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn desktops() {
        assert_eq!(FileManager::from_desktop("Pantheon"), FileManager::Files);
        assert_eq!(FileManager::from_desktop("X-Cinnamon"), FileManager::Nemo);
        assert_eq!(FileManager::from_desktop("GNOME"), FileManager::Other);
    }

    #[test]
    fn bookmarks_keep_the_persons_own() {
        let current = "file:///home/u/Documenti\nfile:///home/u/Drive Drive\n";
        let wanted = vec![("file:///home/u/Drive".to_string(), "Drive".to_string())];
        // The person added Drive themselves: leave it, it is not ours.
        let (new, ours) = merge_bookmarks(current, &set(&[]), &wanted);
        assert_eq!(new, current);
        assert!(ours.is_empty());
    }

    #[test]
    fn bookmarks_added_renamed_removed() {
        let wanted = vec![("file:///home/u/Drive".to_string(), "Drive".to_string())];
        let (new, ours) = merge_bookmarks("file:///home/u/Documenti\n", &set(&[]), &wanted);
        assert_eq!(
            new,
            "file:///home/u/Documenti\nfile:///home/u/Drive Drive\n"
        );
        assert_eq!(ours, set(&["file:///home/u/Drive"]));

        let renamed = vec![("file:///home/u/Drive".to_string(), "Cloud".to_string())];
        let (new, _) = merge_bookmarks(&new, &ours, &renamed);
        assert_eq!(
            new,
            "file:///home/u/Documenti\nfile:///home/u/Drive Cloud\n"
        );

        let (new, ours) = merge_bookmarks(&new, &ours, &[]);
        assert_eq!(new, "file:///home/u/Documenti\n");
        assert!(ours.is_empty());
    }
}
