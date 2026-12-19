//! The background thread that talks to Nextcloud. The UI sends it commands
//! and receives events; nothing here touches GTK widgets.

use crate::config::{Config, Folder};
use crate::nextcloud::{Client, Quota};
use crate::sync::{self, ActivityKind, Conflict, Progress, Resolution, SharedStatus};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Command {
    /// New settings (account, folders, interval, pause).
    Config(Config, Option<String>),
    SyncNow(Option<String>),
    Resolve {
        folder: String,
        rel: String,
        how: Resolution,
    },
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FolderState {
    Waiting,
    Syncing {
        done: usize,
        total: usize,
        current: String,
    },
    Idle {
        last_sync: i64,
    },
    Error(String),
    Paused,
}

#[derive(Debug, Clone)]
pub enum Event {
    Folder {
        id: String,
        state: FolderState,
    },
    Conflicts {
        id: String,
        list: Vec<Conflict>,
    },
    Activity {
        text: String,
        kind: ActivityKind,
        when: i64,
    },
    Quota(Quota),
    AuthFailed,
}

pub struct Worker {
    pub commands: Sender<Command>,
    pub cancel: Arc<AtomicBool>,
}

impl Worker {
    pub fn start(status: SharedStatus) -> (Worker, async_channel::Receiver<Event>) {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::Builder::new()
            .name("sync".into())
            .spawn(move || run(cmd_rx, ev_tx, status, c))
            .expect("cannot start the sync thread");
        (
            Worker {
                commands: cmd_tx,
                cancel,
            },
            ev_rx,
        )
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.commands.send(cmd);
    }
}

fn run(
    commands: Receiver<Command>,
    events: async_channel::Sender<Event>,
    status: SharedStatus,
    cancel: Arc<AtomicBool>,
) {
    let emit = |e: Event| {
        let _ = events.send_blocking(e);
    };
    let mut config = Config::default();
    let mut client: Option<Client> = None;
    let mut next_run = Instant::now() + Duration::from_secs(3600 * 24);
    let mut pending: Option<Option<String>> = None; // folder to sync (None = all)
    let mut conflicts: HashMap<String, Vec<Conflict>> = HashMap::new();

    loop {
        let timeout = next_run.saturating_duration_since(Instant::now());
        let cmd = if pending.is_some() {
            commands.try_recv().ok()
        } else {
            match commands.recv_timeout(timeout) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => {
                    pending = Some(None);
                    None
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };

        match cmd {
            Some(Command::Quit) => return,
            Some(Command::Config(new, password)) => {
                client = match (&new.account, password) {
                    (Some(acc), Some(pw)) => {
                        Some(Client::new(&acc.server, &acc.login_name, &pw, &acc.user_id))
                    }
                    (Some(_), None) => client,
                    (None, _) => None,
                };
                let roots = new
                    .folders
                    .iter()
                    .filter(|f| f.enabled)
                    .map(|f| f.local.clone())
                    .collect();
                status.write().unwrap().set_roots(roots, new.paused);
                let first = config.account.is_none() && new.account.is_some();
                let folders_changed = new.folders != config.folders;
                config = new;
                conflicts.retain(|id, _| config.folders.iter().any(|f| &f.id == id));
                if config.paused {
                    for f in &config.folders {
                        emit(Event::Folder {
                            id: f.id.clone(),
                            state: FolderState::Paused,
                        });
                    }
                } else if first || folders_changed {
                    pending = Some(None);
                }
                next_run = Instant::now() + interval(&config);
                continue;
            }
            Some(Command::SyncNow(folder)) => {
                pending = Some(folder);
            }
            Some(Command::Resolve { folder, rel, how }) => {
                if let (Some(c), Some(f)) =
                    (&client, config.folders.iter().find(|f| f.id == folder))
                {
                    match sync::resolve(c, f, &rel, how) {
                        Ok(()) => {
                            if let Some(list) = conflicts.get_mut(&folder) {
                                list.retain(|x| x.rel != rel);
                                emit(Event::Conflicts {
                                    id: folder.clone(),
                                    list: list.clone(),
                                });
                            }
                            status
                                .write()
                                .unwrap()
                                .set(f.local.join(&rel), sync::FileState::Synced);
                            emit(Event::Activity {
                                text: format!("Conflitto risolto: {rel}"),
                                kind: ActivityKind::Upload,
                                when: crate::nextcloud::now(),
                            });
                        }
                        Err(err) => emit(Event::Activity {
                            text: format!("{rel}: {err}"),
                            kind: ActivityKind::Error,
                            when: crate::nextcloud::now(),
                        }),
                    }
                }
                continue;
            }
            None => {}
        }

        let Some(which) = pending.take() else {
            continue;
        };
        next_run = Instant::now() + interval(&config);
        let Some(client) = client.clone() else {
            continue;
        };
        if config.paused {
            continue;
        }
        cancel.store(false, Ordering::Relaxed);

        match client.quota() {
            Ok(q) => emit(Event::Quota(q)),
            Err(_) => match client.user_info() {
                Ok(_) => {}
                // Only a real 401 means the login is gone.
                Err(e) if e.is_auth() => {
                    emit(Event::AuthFailed);
                    continue;
                }
                // Offline, DNS, server down: show it and retry next round.
                Err(e) => {
                    for f in config.folders.iter().filter(|f| f.enabled) {
                        emit(Event::Folder {
                            id: f.id.clone(),
                            state: FolderState::Error(format!("Nextcloud non raggiungibile. {e}")),
                        });
                    }
                    continue;
                }
            },
        }

        let folders: Vec<Folder> = config
            .folders
            .iter()
            .filter(|f| f.enabled && which.as_ref().is_none_or(|id| &f.id == id))
            .cloned()
            .collect();
        for f in &folders {
            emit(Event::Folder {
                id: f.id.clone(),
                state: FolderState::Waiting,
            });
        }
        for folder in folders {
            // A new command (pause, settings) interrupts between folders.
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let id = folder.id.clone();
            emit(Event::Folder {
                id: id.clone(),
                state: FolderState::Syncing {
                    done: 0,
                    total: 0,
                    current: String::new(),
                },
            });
            let report = |p: Progress| match p {
                Progress::Planned { total } => emit(Event::Folder {
                    id: id.clone(),
                    state: FolderState::Syncing {
                        done: 0,
                        total,
                        current: String::new(),
                    },
                }),
                Progress::Step { done, total, text } => emit(Event::Folder {
                    id: id.clone(),
                    state: FolderState::Syncing {
                        done,
                        total,
                        current: text,
                    },
                }),
                Progress::Activity { text, kind } => emit(Event::Activity {
                    text,
                    kind,
                    when: crate::nextcloud::now(),
                }),
            };
            match sync::sync_folder(&client, &folder, &status, &cancel, &report) {
                Ok(outcome) => {
                    conflicts.insert(id.clone(), outcome.conflicts.clone());
                    emit(Event::Conflicts {
                        id: id.clone(),
                        list: outcome.conflicts,
                    });
                    let state = match outcome.errors.first() {
                        Some((path, err)) if outcome.errors.len() == 1 => {
                            FolderState::Error(format!("{path}: {err}"))
                        }
                        Some(_) => FolderState::Error(format!(
                            "{} file non sincronizzati",
                            outcome.errors.len()
                        )),
                        None => FolderState::Idle {
                            last_sync: crate::nextcloud::now(),
                        },
                    };
                    emit(Event::Folder { id, state });
                }
                Err(err) => {
                    if err.starts_with("Accesso negato") {
                        emit(Event::AuthFailed);
                    }
                    emit(Event::Folder {
                        id,
                        state: FolderState::Error(err),
                    });
                }
            }
        }
        if let Ok(q) = client.quota() {
            emit(Event::Quota(q));
        }
    }
}

fn interval(config: &Config) -> Duration {
    Duration::from_secs(config.interval_minutes.max(1) as u64 * 60)
}
