//! Two-way synchronisation between a local folder and a Nextcloud folder.
//!
//! For every path we compare three things: the local item, the remote item and
//! what both looked like at the end of the last sync (the "state"). A side
//! that differs from the state has changed. When only one side changed, the
//! change is copied to the other side. When both changed, the file is reported
//! as a conflict and left untouched until the person chooses what to keep.

use crate::config::{self, Folder, EXCLUDE_FILE};
use crate::nextcloud::{Client, RemoteItem};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

// ------------------------------------------------------------ status index

/// Status of a single file, as shown by the emblems in File.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Synced,
    Syncing,
    Error,
}

impl FileState {
    pub fn as_str(self) -> &'static str {
        match self {
            FileState::Synced => "synced",
            FileState::Syncing => "syncing",
            FileState::Error => "error",
        }
    }
}

/// Files that are not in sync right now. Anything inside a synced folder that
/// isn't listed here is in sync.
#[derive(Debug, Default)]
pub struct StatusIndex {
    map: HashMap<PathBuf, FileState>,
    paused: bool,
    roots: Vec<PathBuf>,
}

pub type SharedStatus = Arc<RwLock<StatusIndex>>;

impl StatusIndex {
    pub fn set(&mut self, path: PathBuf, state: FileState) {
        if state == FileState::Synced {
            self.map.remove(&path);
        } else {
            self.map.insert(path, state);
        }
    }

    pub fn clear_under(&mut self, root: &Path) {
        self.map.retain(|p, _| !p.starts_with(root));
    }

    pub fn set_roots(&mut self, roots: Vec<PathBuf>, paused: bool) {
        self.roots = roots;
        self.paused = paused;
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// "synced", "syncing", "error", "paused" or "" (not ours).
    pub fn query(&self, path: &Path) -> &'static str {
        if !self.roots.iter().any(|r| path.starts_with(r)) {
            return "";
        }
        if self.paused {
            return "paused";
        }
        let mut worst = FileState::Synced;
        for (p, s) in &self.map {
            if p.starts_with(path) {
                match s {
                    FileState::Error => return "error",
                    FileState::Syncing => worst = FileState::Syncing,
                    FileState::Synced => {}
                }
            }
        }
        worst.as_str()
    }
}

// ------------------------------------------------------------- saved state

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub is_dir: bool,
    /// Local size and modification time after the last sync.
    pub size: u64,
    pub mtime: i64,
    /// Remote ETag after the last sync ("" forces a fresh listing).
    pub etag: String,
}

pub type State = HashMap<String, Entry>;

pub fn load_state(folder_id: &str) -> State {
    std::fs::read_to_string(config::state_path(folder_id))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(folder_id: &str, state: &State) {
    let path = config::state_path(folder_id);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string(state) {
        config::write_atomic(&path, json.as_bytes());
    }
}

pub fn delete_state(folder_id: &str) {
    let _ = std::fs::remove_file(config::state_path(folder_id));
}

// -------------------------------------------------------------- exclusions

const ALWAYS_EXCLUDED: &[&str] = &[
    ".~ed-*",
    EXCLUDE_FILE,
    ".~lock.*#",
    "~$*",
    "*.part",
    "*.filepart",
    ".*.swp",
    "*~",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
    ".directory",
];

pub struct Excludes {
    patterns: Vec<(glob::Pattern, bool)>, // (pattern, only directories)
}

impl Excludes {
    pub fn load(folder: &Folder) -> Self {
        let mut raw: Vec<String> = ALWAYS_EXCLUDED.iter().map(|s| s.to_string()).collect();
        if folder.skip_hidden {
            raw.push(".*".into());
            raw.push("*.tmp".into());
        }
        raw.extend(read_user_excludes(&folder.local));
        let patterns = raw
            .iter()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                let dir_only = line.ends_with('/');
                glob::Pattern::new(line.trim_end_matches('/'))
                    .ok()
                    .map(|p| (p, dir_only))
            })
            .collect();
        Self { patterns }
    }

    /// `rel` is the path relative to the synced folder.
    pub fn is_excluded(&self, rel: &str, is_dir: bool) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        self.patterns
            .iter()
            .any(|(p, dir_only)| (!dir_only || is_dir) && (p.matches(name) || p.matches(rel)))
    }
}

pub fn read_user_excludes(local_root: &Path) -> Vec<String> {
    std::fs::read_to_string(local_root.join(EXCLUDE_FILE))
        .map(|s| {
            s.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn write_user_excludes(local_root: &Path, lines: &[String]) -> std::io::Result<()> {
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    std::fs::write(local_root.join(EXCLUDE_FILE), text)
}

// --------------------------------------------------------------- the scan

#[derive(Debug, Clone)]
pub struct LocalItem {
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

fn local_meta(path: &Path) -> Option<LocalItem> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    Some(LocalItem {
        is_dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        mtime: meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    })
}

fn scan_local(root: &Path, ex: &Excludes) -> HashMap<String, LocalItem> {
    let mut out = HashMap::new();
    let mut stack = vec![String::new()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&dir)) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            let Some(item) = local_meta(&entry.path()) else {
                continue;
            };
            if ex.is_excluded(&rel, item.is_dir) {
                continue;
            }
            if item.is_dir {
                stack.push(rel.clone());
            }
            out.insert(rel, item);
        }
    }
    out
}

fn join_remote(root: &str, rel: &str) -> String {
    match (root.is_empty(), rel.is_empty()) {
        (true, _) => rel.to_string(),
        (false, true) => root.to_string(),
        _ => format!("{root}/{rel}"),
    }
}

fn scan_remote(
    client: &Client,
    root: &str,
    state: &State,
    ex: &Excludes,
    cancel: &AtomicBool,
) -> Result<HashMap<String, RemoteItem>, String> {
    let mut out = HashMap::new();
    let mut stack = vec![String::new()];
    let prefix = if root.is_empty() {
        String::new()
    } else {
        format!("{root}/")
    };
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Interrotta".into());
        }
        let items = client.list(&join_remote(root, &dir)).map_err(|e| e.0)?;
        for mut item in items {
            let rel = item
                .path
                .strip_prefix(&prefix)
                .unwrap_or(&item.path)
                .to_string();
            if rel.is_empty() || ex.is_excluded(&rel, item.is_dir) {
                continue;
            }
            item.path = rel.clone();
            if item.is_dir {
                match state.get(&rel) {
                    // Nextcloud changes a folder's ETag whenever anything inside
                    // it changes: an unchanged ETag means an unchanged subtree.
                    Some(s) if s.is_dir && !s.etag.is_empty() && s.etag == item.etag => {
                        let sub = format!("{rel}/");
                        for (p, e) in state.iter().filter(|(p, _)| p.starts_with(&sub)) {
                            out.insert(
                                p.clone(),
                                RemoteItem {
                                    path: p.clone(),
                                    is_dir: e.is_dir,
                                    etag: e.etag.clone(),
                                    size: e.size,
                                    mtime: e.mtime,
                                },
                            );
                        }
                    }
                    _ => stack.push(rel.clone()),
                }
            }
            out.insert(rel, item);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- planning

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    MkdirLocal(String),
    MkdirRemote(String),
    Download(String),
    Upload(String),
    DeleteLocal(String),
    DeleteRemote(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    pub rel: String,
    pub local_size: u64,
    pub local_mtime: i64,
    pub remote_size: u64,
    pub remote_mtime: i64,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub actions: Vec<Action>,
    pub conflicts: Vec<Conflict>,
    pub errors: Vec<(String, String)>,
    /// Paths whose state entry must be dropped (gone on both sides).
    pub forget: Vec<String>,
    /// Paths that are already identical but missing from the state.
    pub adopt: Vec<String>,
}

fn local_unchanged(l: &LocalItem, s: &Entry) -> bool {
    l.is_dir == s.is_dir && (l.is_dir || (l.size == s.size && l.mtime == s.mtime))
}

pub fn plan(
    local: &HashMap<String, LocalItem>,
    remote: &HashMap<String, RemoteItem>,
    state: &State,
) -> Plan {
    let mut p = Plan::default();
    let all: BTreeSet<&String> = local
        .keys()
        .chain(remote.keys())
        .chain(state.keys())
        .collect();
    let mut skip: Vec<String> = vec![];

    for path in all {
        if skip.iter().any(|s| path.starts_with(s.as_str())) {
            continue;
        }
        let sub = format!("{path}/");
        match (local.get(path), remote.get(path), state.get(path)) {
            (Some(l), Some(r), s) => {
                if l.is_dir && r.is_dir {
                    if s.is_none() {
                        p.adopt.push(path.clone());
                    }
                } else if l.is_dir != r.is_dir {
                    p.errors.push((
                        path.clone(),
                        "È una cartella da una parte e un file dall'altra".into(),
                    ));
                    skip.push(sub);
                } else {
                    let lchg = s.is_none_or(|s| !local_unchanged(l, s));
                    let rchg = s.is_none_or(|s| s.etag != r.etag);
                    match (lchg, rchg) {
                        (false, false) => {}
                        (true, false) => p.actions.push(Action::Upload(path.clone())),
                        (false, true) => p.actions.push(Action::Download(path.clone())),
                        (true, true) => {
                            if s.is_none() && l.size == r.size && (l.mtime - r.mtime).abs() <= 1 {
                                // Same file on both sides already (first sync).
                                p.adopt.push(path.clone());
                            } else {
                                p.conflicts.push(Conflict {
                                    rel: path.clone(),
                                    local_size: l.size,
                                    local_mtime: l.mtime,
                                    remote_size: r.size,
                                    remote_mtime: r.mtime,
                                });
                            }
                        }
                    }
                }
            }
            (Some(l), None, Some(s)) => {
                // Deleted on Nextcloud.
                if l.is_dir {
                    let untouched = local
                        .iter()
                        .filter(|(k, _)| k.starts_with(&sub))
                        .all(|(k, v)| state.get(k).is_some_and(|s| local_unchanged(v, s)));
                    if untouched {
                        p.actions.push(Action::DeleteLocal(path.clone()));
                        skip.push(sub);
                    } else {
                        p.actions.push(Action::MkdirRemote(path.clone()));
                    }
                } else if local_unchanged(l, s) {
                    p.actions.push(Action::DeleteLocal(path.clone()));
                } else {
                    p.actions.push(Action::Upload(path.clone()));
                }
            }
            (Some(l), None, None) => p.actions.push(if l.is_dir {
                Action::MkdirRemote(path.clone())
            } else {
                Action::Upload(path.clone())
            }),
            (None, Some(r), Some(s)) => {
                // Deleted on this computer.
                if r.etag == s.etag && r.is_dir == s.is_dir {
                    p.actions.push(Action::DeleteRemote(path.clone()));
                    if r.is_dir {
                        skip.push(sub);
                    }
                } else if r.is_dir {
                    p.actions.push(Action::MkdirLocal(path.clone()));
                } else {
                    p.actions.push(Action::Download(path.clone()));
                }
            }
            (None, Some(r), None) => p.actions.push(if r.is_dir {
                Action::MkdirLocal(path.clone())
            } else {
                Action::Download(path.clone())
            }),
            (None, None, Some(_)) => p.forget.push(path.clone()),
            (None, None, None) => {}
        }
    }
    p
}

// --------------------------------------------------------------- execution

#[derive(Debug, Clone)]
pub enum Progress {
    Planned {
        total: usize,
    },
    Step {
        done: usize,
        total: usize,
        text: String,
    },
    Activity {
        text: String,
        kind: ActivityKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Upload,
    Download,
    Delete,
    Conflict,
    Error,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub conflicts: Vec<Conflict>,
    pub errors: Vec<(String, String)>,
    pub files_changed: usize,
}

/// Move a local file or folder to the trash, falling back to deleting it.
fn trash(path: &Path) -> std::io::Result<()> {
    let file = gtk::gio::File::for_path(path);
    if file.trash(gtk::gio::Cancellable::NONE).is_ok() {
        return Ok(());
    }
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

use gtk::gio::prelude::FileExt;

pub fn sync_folder(
    client: &Client,
    folder: &Folder,
    status: &SharedStatus,
    cancel: &AtomicBool,
    report: &dyn Fn(Progress),
) -> Result<Outcome, String> {
    let root = &folder.local;
    if !root.is_dir() {
        return Err(format!(
            "La cartella {} non esiste o non è raggiungibile",
            config::fmt_home(root)
        ));
    }
    let ex = Excludes::load(folder);
    let mut state = load_state(&folder.id);

    match client.stat(&folder.remote).map_err(|e| e.0)? {
        Some(r) if r.is_dir => {}
        _ => {
            return Err(format!(
                "La cartella {} non esiste su Nextcloud",
                folder.remote_display()
            ))
        }
    }

    let local = scan_local(root, &ex);
    let remote = scan_remote(client, &folder.remote, &state, &ex, cancel)?;

    // Safety net: an empty side with a non-empty history almost always means
    // an unmounted disk or a server problem, not that everything was deleted.
    if state.len() > 5 {
        if local.is_empty() {
            return Err(
                "La cartella locale è vuota: sincronizzazione sospesa per sicurezza".into(),
            );
        }
        if remote.is_empty() {
            return Err(
                "La cartella su Nextcloud è vuota: sincronizzazione sospesa per sicurezza".into(),
            );
        }
    }

    let plan = plan(&local, &remote, &state);
    let mut outcome = Outcome {
        conflicts: plan.conflicts.clone(),
        errors: plan.errors.clone(),
        files_changed: 0,
    };

    for path in &plan.forget {
        state.remove(path);
    }
    for path in &plan.adopt {
        if let (Some(l), Some(r)) = (local.get(path), remote.get(path)) {
            state.insert(
                path.clone(),
                Entry {
                    is_dir: l.is_dir,
                    size: l.size,
                    mtime: l.mtime,
                    etag: r.etag.clone(),
                },
            );
        }
    }

    // Status for the emblems in File.
    {
        let mut st = status.write().unwrap();
        st.clear_under(root);
        for a in &plan.actions {
            let rel = match a {
                Action::Upload(p) | Action::Download(p) | Action::MkdirLocal(p) => p,
                _ => continue,
            };
            st.set(root.join(rel), FileState::Syncing);
        }
        for c in &plan.conflicts {
            st.set(root.join(&c.rel), FileState::Error);
        }
        for (p, _) in &plan.errors {
            st.set(root.join(p), FileState::Error);
        }
    }

    // Folders first (parents before children), then files, then deletions
    // (children before parents).
    let mut actions = plan.actions.clone();
    actions.sort_by_key(|a| match a {
        Action::MkdirLocal(_) | Action::MkdirRemote(_) => 0,
        Action::Download(_) | Action::Upload(_) => 1,
        Action::DeleteLocal(_) | Action::DeleteRemote(_) => 2,
    });
    let (head, mut deletions): (Vec<_>, Vec<_>) = actions
        .into_iter()
        .partition(|a| !matches!(a, Action::DeleteLocal(_) | Action::DeleteRemote(_)));
    deletions.sort_by(|a, b| action_path(b).cmp(action_path(a)));
    let actions: Vec<Action> = head.into_iter().chain(deletions).collect();

    let total = actions.len();
    report(Progress::Planned { total });
    let mut failed_dirs: Vec<String> = vec![];

    for (i, action) in actions.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let rel = action_path(action).to_string();
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        report(Progress::Step {
            done: i,
            total,
            text: name.clone(),
        });
        let local_path = root.join(&rel);
        let remote_path = join_remote(&folder.remote, &rel);
        let parent_rel = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_string())
            .unwrap_or_default();
        let parent_remote = join_remote(&folder.remote, &parent_rel);

        let result: Result<Option<Entry>, String> = match action {
            Action::MkdirLocal(_) => std::fs::create_dir_all(&local_path)
                .map(|_| {
                    Some(Entry {
                        is_dir: true,
                        size: 0,
                        mtime: 0,
                        etag: String::new(),
                    })
                })
                .map_err(|e| e.to_string()),
            Action::MkdirRemote(_) => client
                .mkcol(&remote_path)
                .map(|_| {
                    Some(Entry {
                        is_dir: true,
                        size: 0,
                        mtime: 0,
                        etag: String::new(),
                    })
                })
                .map_err(|e| e.0),
            Action::Download(_) => {
                let r = &remote[&rel];
                client
                    .download(&remote_path, &local_path, r.mtime)
                    .map_err(|e| e.0)
                    .and_then(|_| {
                        local_meta(&local_path)
                            .map(|l| {
                                Some(Entry {
                                    is_dir: false,
                                    size: l.size,
                                    mtime: l.mtime,
                                    etag: r.etag.clone(),
                                })
                            })
                            .ok_or_else(|| "File scaricato non trovato".to_string())
                    })
                    .inspect(|_| {
                        report(Progress::Activity {
                            text: format!(
                                "{name} scaricato in {}",
                                config::fmt_home(local_path.parent().unwrap_or(root))
                            ),
                            kind: ActivityKind::Download,
                        })
                    })
            }
            Action::Upload(_) => {
                let before = local_meta(&local_path);
                if !parent_rel.is_empty() && failed_dirs.iter().any(|d| rel.starts_with(d.as_str()))
                {
                    Err("Cartella superiore non creata".into())
                } else {
                    let _ = client.mkdirs(&parent_remote);
                    client
                        .upload(&local_path, &remote_path)
                        .map_err(|e| e.0)
                        .and_then(|etag| {
                            let etag = match etag {
                                Some(e) => e,
                                None => client
                                    .stat(&remote_path)
                                    .map_err(|e| e.0)?
                                    .map(|r| r.etag)
                                    .unwrap_or_default(),
                            };
                            let l = before.ok_or_else(|| "File locale scomparso".to_string())?;
                            Ok(Some(Entry {
                                is_dir: false,
                                size: l.size,
                                mtime: l.mtime,
                                etag,
                            }))
                        })
                        .inspect(|_| {
                            report(Progress::Activity {
                                text: format!(
                                    "{name} caricato in {}",
                                    folder_remote_parent(folder, &parent_rel)
                                ),
                                kind: ActivityKind::Upload,
                            })
                        })
                }
            }
            Action::DeleteLocal(_) => trash(&local_path)
                .map(|_| None)
                .map_err(|e| e.to_string())
                .inspect(|_| {
                    report(Progress::Activity {
                        text: format!("{name} spostato nel cestino (eliminato su Nextcloud)"),
                        kind: ActivityKind::Delete,
                    })
                }),
            Action::DeleteRemote(_) => client
                .delete(&remote_path)
                .map(|_| None)
                .map_err(|e| e.0)
                .inspect(|_| {
                    report(Progress::Activity {
                        text: format!(
                            "{name} eliminato da Nextcloud (eliminato su questo computer)"
                        ),
                        kind: ActivityKind::Delete,
                    })
                }),
        };

        let mut st = status.write().unwrap();
        match result {
            Ok(Some(entry)) => {
                state.insert(rel.clone(), entry);
                st.set(local_path, FileState::Synced);
                outcome.files_changed += 1;
            }
            Ok(None) => {
                let sub = format!("{rel}/");
                state.retain(|k, _| k != &rel && !k.starts_with(&sub));
                st.set(local_path, FileState::Synced);
                outcome.files_changed += 1;
            }
            Err(err) => {
                if matches!(action, Action::MkdirLocal(_) | Action::MkdirRemote(_)) {
                    failed_dirs.push(format!("{rel}/"));
                }
                st.set(local_path, FileState::Error);
                report(Progress::Activity {
                    text: format!("{name}: {err}"),
                    kind: ActivityKind::Error,
                });
                outcome.errors.push((rel, err));
            }
        }
        // Save from time to time so a crash doesn't lose much.
        if i % 50 == 49 {
            save_state(&folder.id, &state);
        }
    }

    // Folder ETags: remember them only where everything inside is settled, so
    // the next scan can skip unchanged subtrees. Folders we touched get a fresh
    // listing next time (their ETag changed on the server anyway).
    let unsettled: Vec<String> = outcome
        .errors
        .iter()
        .map(|(p, _)| p.clone())
        .chain(outcome.conflicts.iter().map(|c| c.rel.clone()))
        .chain(actions.iter().map(|a| action_path(a).to_string()))
        .collect();
    for (path, entry) in state.iter_mut() {
        if !entry.is_dir {
            continue;
        }
        let sub = format!("{path}/");
        let touched = unsettled.iter().any(|u| u == path || u.starts_with(&sub));
        entry.etag = match (touched, remote.get(path)) {
            (false, Some(r)) => r.etag.clone(),
            _ => String::new(),
        };
    }
    save_state(&folder.id, &state);

    for c in &outcome.conflicts {
        report(Progress::Activity {
            text: format!(
                "{} modificato sia qui che sul server",
                c.rel.rsplit('/').next().unwrap_or(&c.rel)
            ),
            kind: ActivityKind::Conflict,
        });
    }
    Ok(outcome)
}

fn folder_remote_parent(folder: &Folder, parent_rel: &str) -> String {
    format!("/{}", join_remote(&folder.remote, parent_rel))
}

fn action_path(a: &Action) -> &str {
    match a {
        Action::MkdirLocal(p)
        | Action::MkdirRemote(p)
        | Action::Download(p)
        | Action::Upload(p)
        | Action::DeleteLocal(p)
        | Action::DeleteRemote(p) => p,
    }
}

// --------------------------------------------------------------- conflicts

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    KeepLocal,
    KeepRemote,
    KeepBoth,
}

/// "Relazione.md" -> "Relazione (conflitto 18-12-2026).md"
pub fn conflict_name(name: &str, date: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} (conflitto {date}).{ext}"),
        _ => format!("{name} (conflitto {date})"),
    }
}

pub fn resolve(client: &Client, folder: &Folder, rel: &str, how: Resolution) -> Result<(), String> {
    let local_path = folder.local.join(rel);
    let remote_path = join_remote(&folder.remote, rel);
    let mut state = load_state(&folder.id);
    match how {
        Resolution::KeepLocal => {
            let l = local_meta(&local_path).ok_or("File locale non trovato")?;
            let etag = client.upload(&local_path, &remote_path).map_err(|e| e.0)?;
            let etag = match etag {
                Some(e) => e,
                None => client
                    .stat(&remote_path)
                    .map_err(|e| e.0)?
                    .map(|r| r.etag)
                    .unwrap_or_default(),
            };
            state.insert(
                rel.into(),
                Entry {
                    is_dir: false,
                    size: l.size,
                    mtime: l.mtime,
                    etag,
                },
            );
        }
        Resolution::KeepRemote => {
            let r = client
                .stat(&remote_path)
                .map_err(|e| e.0)?
                .ok_or("File non trovato su Nextcloud")?;
            trash(&local_path).map_err(|e| e.to_string())?;
            client
                .download(&remote_path, &local_path, r.mtime)
                .map_err(|e| e.0)?;
            let l = local_meta(&local_path).ok_or("File scaricato non trovato")?;
            state.insert(
                rel.into(),
                Entry {
                    is_dir: false,
                    size: l.size,
                    mtime: l.mtime,
                    etag: r.etag,
                },
            );
        }
        Resolution::KeepBoth => {
            let r = client
                .stat(&remote_path)
                .map_err(|e| e.0)?
                .ok_or("File non trovato su Nextcloud")?;
            let date = gtk::glib::DateTime::now_local()
                .and_then(|d| d.format("%d-%m-%Y"))
                .map(|s| s.to_string())
                .unwrap_or_default();
            let name = local_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let copy = local_path.with_file_name(conflict_name(&name, &date));
            // The server's version becomes a new file next to the local one;
            // the next sync uploads it as a new file.
            client
                .download(&remote_path, &copy, r.mtime)
                .map_err(|e| e.0)?;
            let l = local_meta(&local_path).ok_or("File locale non trovato")?;
            let etag = client.upload(&local_path, &remote_path).map_err(|e| e.0)?;
            let etag = match etag {
                Some(e) => e,
                None => client
                    .stat(&remote_path)
                    .map_err(|e| e.0)?
                    .map(|r| r.etag)
                    .unwrap_or_default(),
            };
            state.insert(
                rel.into(),
                Entry {
                    is_dir: false,
                    size: l.size,
                    mtime: l.mtime,
                    etag,
                },
            );
        }
    }
    save_state(&folder.id, &state);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(size: u64, mtime: i64) -> LocalItem {
        LocalItem {
            is_dir: false,
            size,
            mtime,
        }
    }
    fn ld() -> LocalItem {
        LocalItem {
            is_dir: true,
            size: 0,
            mtime: 0,
        }
    }
    fn r(etag: &str, size: u64) -> RemoteItem {
        RemoteItem {
            path: String::new(),
            is_dir: false,
            etag: etag.into(),
            size,
            mtime: 100,
        }
    }
    fn rd(etag: &str) -> RemoteItem {
        RemoteItem {
            path: String::new(),
            is_dir: true,
            etag: etag.into(),
            size: 0,
            mtime: 100,
        }
    }
    fn s(size: u64, mtime: i64, etag: &str) -> Entry {
        Entry {
            is_dir: false,
            size,
            mtime,
            etag: etag.into(),
        }
    }
    fn sd(etag: &str) -> Entry {
        Entry {
            is_dir: true,
            size: 0,
            mtime: 0,
            etag: etag.into(),
        }
    }
    fn m<T: Clone>(items: &[(&str, T)]) -> HashMap<String, T> {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn new_files_go_to_the_other_side() {
        let p = plan(
            &m(&[("a.txt", l(1, 1))]),
            &m(&[("b.txt", r("e", 2))]),
            &State::new(),
        );
        assert!(p.actions.contains(&Action::Upload("a.txt".into())));
        assert!(p.actions.contains(&Action::Download("b.txt".into())));
    }

    #[test]
    fn one_sided_changes() {
        let st = m(&[("a", s(1, 1, "e1")), ("b", s(1, 1, "e1"))]);
        let p = plan(
            &m(&[("a", l(2, 5)), ("b", l(1, 1))]),
            &m(&[("a", r("e1", 1)), ("b", r("e2", 3))]),
            &st,
        );
        assert_eq!(
            p.actions,
            vec![Action::Upload("a".into()), Action::Download("b".into())]
        );
    }

    #[test]
    fn both_changed_is_a_conflict() {
        let st = m(&[("a", s(1, 1, "e1"))]);
        let p = plan(&m(&[("a", l(2, 5))]), &m(&[("a", r("e2", 3))]), &st);
        assert!(p.actions.is_empty());
        assert_eq!(p.conflicts.len(), 1);
    }

    #[test]
    fn deletions_propagate_only_when_unchanged() {
        let st = m(&[
            ("a", s(1, 1, "e1")),
            ("b", s(1, 1, "e1")),
            ("c", s(1, 1, "e1")),
            ("d", s(1, 1, "e1")),
        ]);
        let p = plan(
            // a deleted remotely & unchanged locally -> delete locally
            // b deleted remotely but changed locally -> upload again
            &m(&[("a", l(1, 1)), ("b", l(9, 9))]),
            // c deleted locally & unchanged remotely -> delete remotely
            // d deleted locally but changed remotely -> download again
            &m(&[("c", r("e1", 1)), ("d", r("e9", 1))]),
            &st,
        );
        assert!(p.actions.contains(&Action::DeleteLocal("a".into())));
        assert!(p.actions.contains(&Action::Upload("b".into())));
        assert!(p.actions.contains(&Action::DeleteRemote("c".into())));
        assert!(p.actions.contains(&Action::Download("d".into())));
    }

    #[test]
    fn whole_folder_deleted_remotely() {
        let st = m(&[
            ("x", sd("d1")),
            ("x/a", s(1, 1, "e")),
            ("x/b", s(1, 1, "e")),
        ]);
        let p = plan(
            &m(&[("x", ld()), ("x/a", l(1, 1)), ("x/b", l(1, 1))]),
            &HashMap::new(),
            &st,
        );
        assert_eq!(p.actions, vec![Action::DeleteLocal("x".into())]);
    }

    #[test]
    fn folder_deleted_locally_but_changed_remotely_is_kept() {
        let st = m(&[
            ("x", sd("d1")),
            ("x/a", s(1, 1, "e")),
            ("x/b", s(1, 1, "e")),
        ]);
        let p = plan(
            &HashMap::new(),
            &m(&[("x", rd("d2")), ("x/a", r("e", 1)), ("x/b", r("new", 1))]),
            &st,
        );
        assert!(p.actions.contains(&Action::MkdirLocal("x".into())));
        assert!(p.actions.contains(&Action::DeleteRemote("x/a".into())));
        assert!(p.actions.contains(&Action::Download("x/b".into())));
    }

    #[test]
    fn identical_files_on_first_sync_are_adopted() {
        let p = plan(
            &m(&[("a", l(5, 100))]),
            &m(&[("a", r("e", 5))]),
            &State::new(),
        );
        assert!(p.actions.is_empty() && p.conflicts.is_empty());
        assert_eq!(p.adopt, vec!["a".to_string()]);
    }

    #[test]
    fn excludes() {
        let folder = Folder {
            id: "t".into(),
            name: "t".into(),
            local: PathBuf::from("/nonexistent"),
            remote: String::new(),
            enabled: true,
            skip_hidden: true,
        };
        let ex = Excludes::load(&folder);
        assert!(ex.is_excluded(".~lock.doc.odt#", false));
        assert!(ex.is_excluded("a/.git", true));
        assert!(ex.is_excluded("x.tmp", false));
        assert!(!ex.is_excluded("Foto/IMG.jpg", false));
    }

    #[test]
    fn conflict_names() {
        assert_eq!(
            conflict_name("Relazione.md", "18-12-2026"),
            "Relazione (conflitto 18-12-2026).md"
        );
        assert_eq!(conflict_name("README", "1"), "README (conflitto 1)");
    }

    #[test]
    fn status_query() {
        let mut st = StatusIndex::default();
        st.set_roots(vec![PathBuf::from("/home/u/Drive")], false);
        st.set(
            PathBuf::from("/home/u/Drive/Foto/a.jpg"),
            FileState::Syncing,
        );
        assert_eq!(st.query(Path::new("/home/u/Drive/Foto")), "syncing");
        assert_eq!(st.query(Path::new("/home/u/Drive/Documenti")), "synced");
        assert_eq!(st.query(Path::new("/home/u/Altro")), "");
    }
}
