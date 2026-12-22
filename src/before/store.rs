//! The private files behind the list. Several windows share them, so each
//! change happens under the lock of their directory.
use super::{Entry, Key, Once, Spot};
use crate::{
    agents::resume,
    layout_store::Place,
    sessions::Session,
    state_file::{Directory, StateFile},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

const FILE: StateFile = StateFile {
    name: "sessions.json",
    label: "Open sessions",
    limit: 4 * 1024 * 1024,
};
const SCREENS: StateFile = StateFile {
    name: "last-screens.json",
    label: "Last screens",
    limit: 8 * 1024 * 1024,
};
/// All screens together. JSON makes them a little longer.
const SCREEN_BYTES: usize = 5 * 1024 * 1024;
/// How long an ended session counts as ended by a shutdown.
const SHUTDOWN: u64 = 30;
/// Older sessions are of no use to anyone.
const KEPT: usize = 200;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contents {
    /// The daemon that `open` is about.
    pub daemon: String,
    pub open: Vec<Entry>,
    pub before: Vec<Entry>,
    pub spots: Vec<Spot>,
}

/// What a window sees now.
pub(super) struct Seen {
    /// None when no daemon runs.
    pub daemon: Option<String>,
    /// The sessions in the worktrees of this window.
    pub here: Vec<Entry>,
    /// Every session of the daemon, with its identity.
    pub alive: Vec<(u64, Option<String>)>,
    /// Sessions that ended by themselves or by the user's word.
    pub closed: HashSet<u64>,
    pub places: Vec<(PathBuf, Place)>,
    pub now: u64,
}

impl Contents {
    pub fn update(&mut self, seen: Seen) {
        let daemon = seen.daemon.unwrap_or_default();
        // A hot restart can make a new socket and keeps the programs.
        let survived = |e: &Entry| {
            let same = |(id, identity): &(u64, _)| *id == e.key.id && *identity == e.identity;
            e.identity.is_some() && seen.alive.iter().any(same)
        };
        // It can also refuse a connection for a moment. No window may show the
        // worktree of such a session now, so what is known of it stays.
        let mut kept: Vec<_> = self.before.extract_if(.., |e| survived(e)).collect();
        if self.daemon != daemon {
            let open = std::mem::take(&mut self.open);
            let (still, ended): (Vec<_>, Vec<_>) = open.into_iter().partition(survived);
            kept.extend(still);
            let ended: Vec<_> = ended
                .into_iter()
                .map(|e| Entry { gone: None, ..e })
                .collect();
            // A conversation that was open again since then is offered once.
            let again = |e: &Entry| {
                e.conversation.is_some()
                    && ended
                        .iter()
                        .any(|n| n.conversation == e.conversation && n.agent == e.agent)
            };
            self.before.retain(|e| !again(e));
            self.before.extend(ended);
            let extra = self.before.len().saturating_sub(KEPT);
            self.before.drain(..extra);
            self.daemon = daemon;
        }
        for entry in kept {
            self.keep(entry);
        }
        self.open.retain_mut(|e| {
            if seen.alive.iter().any(|(id, _)| *id == e.key.id) {
                e.gone = None;
                return true;
            }
            let gone = *e.gone.get_or_insert(seen.now);
            !seen.closed.contains(&e.key.id) && seen.now.saturating_sub(gone) < SHUTDOWN
        });
        for mut entry in seen.here {
            match self.open.iter_mut().find(|e| e.key == entry.key) {
                Some(old) => {
                    // An agent that was opened again reports its conversation
                    // only after a while.
                    if entry.conversation.is_none() && entry.agent == old.agent {
                        entry.conversation = old.conversation.take();
                    }
                    // A new time alone is no reason to write the file.
                    let seen = old.seen;
                    *old = entry;
                    if old.seen.saturating_sub(seen) < 600 {
                        old.seen = seen;
                    }
                }
                None => self.open.push(entry),
            }
        }
        for (root, place) in seen.places {
            // A shutdown closes the tabs one by one. Wait until it is clear
            // that this is none.
            if self.open.iter().any(|e| e.root == root && e.gone.is_some()) {
                continue;
            }
            let daemon = self.daemon.clone();
            self.spots.retain(|s| s.daemon != daemon || s.root != root);
            self.spots.push(Spot {
                daemon,
                root,
                place,
            });
        }
        self.spots.sort_by(|a, b| a.root.cmp(&b.root));
        self.forget_spots();
    }

    /// Note a session and the place of its tab under the daemon of now.
    fn keep(&mut self, mut entry: Entry) {
        let of = |s: &Spot, daemon: &str| s.daemon == daemon && s.root == entry.root;
        if !self.spots.iter().any(|s| of(s, &self.daemon))
            && let Some(old) = self.spots.iter().find(|s| of(s, &entry.key.daemon))
        {
            let daemon = self.daemon.clone();
            self.spots.push(Spot {
                daemon,
                ..old.clone()
            });
        }
        entry.key.daemon.clone_from(&self.daemon);
        if !self.open.iter().any(|e| e.key == entry.key) {
            self.open.push(entry);
        }
    }

    /// The session that has the conversation of `entry`. An agent reports it
    /// only after a while, so what was noted at its start counts until then.
    fn running(
        &self,
        entry: &Entry,
        alive: &[(u64, Option<String>)],
        rows: &[Session],
    ) -> Option<u64> {
        let wanted = entry.wanted()?;
        let has = |e: &&Entry| {
            e.gone.is_none()
                && e.wanted().as_ref() == Some(&wanted)
                && alive.iter().any(|(id, _)| *id == e.key.id)
                && rows
                    .iter()
                    .find(|s| s.id == e.key.id)
                    .is_none_or(|s| resume::may_have(s, &wanted))
        };
        self.open.iter().find(has).map(|e| e.key.id)
    }

    /// Sessions that were just opened again, with their new keys.
    pub fn reopened(&mut self, daemon: &str, opened: &[(Entry, u64)]) {
        if self.daemon != daemon {
            return;
        }
        for (entry, id) in opened {
            match self.open.iter_mut().find(|e| e.key.id == *id) {
                Some(noted) if noted.conversation.is_none() && noted.agent == entry.agent => {
                    noted.conversation = entry.conversation.clone();
                }
                Some(_) => {}
                None => self.open.push(Entry {
                    key: Key {
                        daemon: daemon.into(),
                        id: *id,
                    },
                    identity: None,
                    ..entry.clone()
                }),
            }
        }
    }

    fn forget_spots(&mut self) {
        let entries = || self.open.iter().chain(&self.before);
        self.spots
            .retain(|s| entries().any(|e| e.key.daemon == s.daemon && e.root == s.root));
    }
}

fn folder(state: &Path) -> PathBuf {
    state.join("before")
}

/// Change the list. The file is written only when its contents differ.
pub(super) fn change<T>(state: &Path, act: impl FnOnce(&mut Contents) -> T) -> io::Result<T> {
    let dir = Directory::private(&folder(state))?.lock()?;
    let old = FILE.read(dir.path())?;
    let mut contents = match &old {
        // A damaged list, or one of a newer version, cannot be continued. Keep
        // it aside, because it may be the only trace of what was open.
        Some(bytes) => serde_json::from_slice(bytes).or_else(|_| {
            let aside = dir.path().join("sessions.unreadable.json");
            fs::rename(dir.path().join(FILE.name), aside).map(|()| Contents::default())
        })?,
        None => Contents::default(),
    };
    let result = act(&mut contents);
    let bytes = serde_json::to_vec(&contents)?;
    if old.as_ref() != Some(&bytes) {
        FILE.write(&dir, &bytes)?;
    }
    Ok(result)
}

#[cfg(not(test))]
pub(super) fn state() -> Result<PathBuf, String> {
    crate::tasks::state_dir().map_err(|e| e.to_string())
}

/// A unit test must never change the user's list. It names a folder itself.
#[cfg(test)]
pub(super) fn state() -> Result<PathBuf, String> {
    Err("Unit tests have no state directory".into())
}

fn failed(e: io::Error) -> String {
    format!("Cannot change the list of earlier sessions · {e}")
}

pub(super) fn claim_in(state: &Path, keys: &[Key]) -> io::Result<Vec<Entry>> {
    change(state, |all| {
        let wanted = |e: &mut Entry| keys.contains(&e.key);
        let taken = all.before.extract_if(.., wanted).collect();
        all.forget_spots();
        taken
    })
}

/// Take entries off the list to open them. Another window that has the same
/// list open gets none of them.
pub fn claim(keys: &[Key]) -> Result<Vec<Entry>, String> {
    claim_in(&state()?, keys).map_err(failed)
}

pub(super) type Running = Option<(String, Vec<(u64, Option<String>)>)>;

/// Start the conversation of `entry`, or say which session has it already.
/// Two agents on one conversation would overwrite each other, so windows wait
/// for each other here.
pub(super) fn once_in(
    state: &Path,
    entry: &Entry,
    rows: &[Session],
    running: impl Fn() -> io::Result<Running>,
    start: impl FnOnce() -> Result<u64, String>,
) -> Result<Once, String> {
    let mut result = None;
    let saved = change(state, |all| {
        let look = |all: &mut Contents| {
            let (daemon, alive) = running().ok()??;
            all.update(Seen {
                daemon: Some(daemon),
                alive: alive.clone(),
                here: vec![],
                closed: HashSet::new(),
                places: vec![],
                now: crate::tasks::observe::now(),
            });
            Some(alive)
        };
        let alive = look(all).unwrap_or_default();
        if let Some(id) = all.running(entry, &alive, rows) {
            result = Some(Ok(Once::Runs(id)));
            return;
        }
        let started = start();
        if let Ok(id) = started
            && look(all).is_some()
        {
            let daemon = all.daemon.clone();
            all.reopened(&daemon, &[(entry.clone(), id)]);
        }
        result = Some(started.map(Once::Started));
    });
    // The session runs even when the note could not be written.
    result.unwrap_or_else(|| Err(saved.map_or_else(failed, |()| "Nothing started".into())))
}

pub fn once(
    entry: &Entry,
    rows: &[Session],
    start: impl FnOnce() -> Result<u64, String>,
) -> Result<Once, String> {
    // Sessions on another machine are not noted.
    if subline_terminal_proto::remote::host().is_some() {
        return start().map(Once::Started);
    }
    once_in(&state()?, entry, rows, super::job::running, start)
}

/// Note what opened, so that another reboot offers the same conversations.
pub fn reopened(opened: &[(Entry, u64)]) -> Result<(), String> {
    let daemon = crate::daemon::path()
        .and_then(|path| super::job::daemon(&path))
        .map_err(failed)?;
    change(&state()?, |all| all.reopened(&daemon, opened)).map_err(failed)
}

/// Entries that did not open are offered again.
pub fn put_back(entries: Vec<Entry>) -> Result<(), String> {
    change(&state()?, |all| all.before.extend(entries)).map_err(failed)
}

pub(super) fn dismiss_in(state: &Path, keys: &[Key]) -> io::Result<()> {
    claim_in(state, keys)?;
    screens(state, |all| all.retain(|(key, _)| !keys.contains(key)))
}

/// Delete the screens of sessions that are open again.
pub fn forget_screens(keys: &[Key]) -> Result<(), String> {
    screens(&state()?, |all| all.retain(|(key, _)| !keys.contains(key))).map_err(failed)
}

/// Forget entries and their screens.
pub fn dismiss(keys: &[Key]) -> Result<(), String> {
    dismiss_in(&state()?, keys).map_err(failed)
}

type Screens = Vec<(Key, String)>;

/// The first ones are the oldest.
fn trim(all: &mut Screens) {
    let mut size: usize = all.iter().map(|(_, text)| text.len()).sum();
    while size > SCREEN_BYTES {
        size -= all.remove(0).1.len();
    }
}

/// Change the saved screens. Without any the file goes away.
pub(super) fn screens(state: &Path, act: impl FnOnce(&mut Screens)) -> io::Result<()> {
    let folder = folder(state);
    if !folder.join(SCREENS.name).try_exists()? {
        let mut all = vec![];
        act(&mut all);
        trim(&mut all);
        if all.is_empty() {
            return Ok(());
        }
        let dir = Directory::private(&folder)?.lock()?;
        return SCREENS.write(&dir, &serde_json::to_vec(&all)?);
    }
    let dir = Directory::private(&folder)?.lock()?;
    let old = SCREENS.read(dir.path())?.unwrap_or_default();
    let mut all: Screens = serde_json::from_slice(&old).unwrap_or_default();
    act(&mut all);
    trim(&mut all);
    if all.is_empty() {
        return fs::remove_file(dir.path().join(SCREENS.name));
    }
    let bytes = serde_json::to_vec(&all)?;
    if bytes != old {
        SCREENS.write(&dir, &bytes)?;
    }
    Ok(())
}

/// The last screen of a session, when it was saved.
pub fn screen(key: &Key) -> Option<String> {
    let dir = folder(&state().ok()?);
    let all: Screens = serde_json::from_slice(&SCREENS.read(&dir).ok()??).ok()?;
    all.into_iter().find(|(k, _)| k == key).map(|(_, s)| s)
}
