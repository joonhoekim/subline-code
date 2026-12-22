//! What the user keeps about a worktree: a name, a note, its place in the list,
//! when it was last used and whether it is to be read. All windows share one
//! file, and the entries stay when sessions and windows end.
pub mod dialog;

use crate::{
    App,
    background::{Job, Pace},
    sessions::clean,
    state_file::{Directory, StateFile},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs, io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FILE: StateFile = StateFile {
    name: "worktrees.json",
    label: "Names and notes",
    limit: 4 * 1024 * 1024,
};
pub const NAME: usize = 80;
pub const NOTE: usize = 400;
/// An entry without a name or note goes when nobody used its worktree for so
/// long. A disk that is not mounted looks like a folder that is gone.
const KEPT: u64 = 180 * 24 * 60 * 60;
/// Passing a worktree on the way to another is no use of it.
const VISIT: Duration = Duration::from_secs(5);
/// A file that cannot be written is tried again after so long.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Label {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The place among the worktrees of its project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// Seconds since the Unix epoch.
    pub used: u64,
    /// The user wants to come back to it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// What a newer version keeps here stays in the file.
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Text { name: String, note: String },
    Order(u32),
    Used(u64),
    Unread(bool),
    Forget,
}

type Entries = HashMap<PathBuf, Label>;
type Edits = Vec<(PathBuf, Edit)>;

/// Tells a file from the one that replaced it.
type Stamp = Option<(u64, i64, i64)>;

/// A path as text where it is text, so that the file can be read by a person.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Name {
    Text(String),
    Bytes(Vec<u8>),
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: Name,
    #[serde(flatten)]
    label: Label,
}

#[derive(Default)]
pub struct Labels {
    /// None keeps everything in this window.
    pub dir: Option<PathBuf>,
    entries: Entries,
    /// Not in the file yet.
    edits: Edits,
    stamp: Stamp,
    /// When the file could not be written. The user knows of it.
    failed: Option<Instant>,
    visit: Option<(PathBuf, Instant, bool)>,
}

pub fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs()
}

fn edit(entries: &mut Entries, path: &Path, edit: &Edit) {
    if *edit == Edit::Forget {
        entries.remove(path);
        return;
    }
    let label = entries.entry(path.to_owned()).or_default();
    match edit.clone() {
        Edit::Text { name, note } => (label.name, label.note) = (name, note),
        Edit::Order(order) => label.order = Some(order),
        // Two windows can be about to save.
        Edit::Used(at) => label.used = label.used.max(at),
        Edit::Unread(unread) => label.unread = unread,
        Edit::Forget => {}
    }
}

/// Of several changes of one kind to a worktree only the last one counts.
fn latest(edits: &mut Edits) {
    let mut seen = HashSet::new();
    let mut kept: Edits = vec![];
    for (path, change) in std::mem::take(edits).into_iter().rev() {
        if seen.insert((path.clone(), std::mem::discriminant(&change))) {
            kept.push((path, change));
        }
    }
    kept.reverse();
    *edits = kept;
}

fn stamp(dir: &Path) -> Stamp {
    let meta = fs::metadata(dir.join(FILE.name)).ok()?;
    Some((meta.ino(), meta.mtime(), meta.mtime_nsec()))
}

fn load(dir: &Path) -> io::Result<Entries> {
    let Some(bytes) = FILE.read(dir)? else {
        return Ok(Entries::new());
    };
    let list: Vec<Entry> = serde_json::from_slice(&bytes)?;
    let entry = |entry: Entry| {
        let path = match entry.path {
            Name::Text(text) => text.into(),
            Name::Bytes(bytes) => OsString::from_vec(bytes).into(),
        };
        (path, entry.label)
    };
    Ok(list.into_iter().map(entry).collect())
}

fn save(dir: &Path, edits: &Edits, now: u64) -> io::Result<Entries> {
    // Hold the lock through the read and the replacement, so that no window
    // loses what another wrote.
    let dir = Directory::private(dir)?.lock()?;
    let mut entries = load(dir.path())?;
    for (path, change) in edits {
        edit(&mut entries, path, change);
    }
    entries.retain(|path, label| {
        let plain = label.name.is_empty()
            && label.note.is_empty()
            && !label.unread
            && label.rest.is_empty();
        !plain || label.used + KEPT > now || path.exists()
    });
    let mut list: Vec<_> = entries.iter().collect();
    list.sort_by_key(|(path, _)| *path);
    let list: Vec<_> = list
        .into_iter()
        .map(|(path, label)| Entry {
            path: match path.to_str() {
                Some(text) => Name::Text(text.to_owned()),
                None => Name::Bytes(path.as_os_str().as_bytes().to_vec()),
            },
            label: label.clone(),
        })
        .collect();
    FILE.write(&dir, &serde_json::to_vec_pretty(&list)?)?;
    Ok(entries)
}

impl Labels {
    pub fn of(&self, root: &Path) -> Option<&Label> {
        self.entries.get(root)
    }

    /// The name the user gave, if they did.
    pub fn name(&self, root: &Path) -> Option<&str> {
        let name = self.of(root).map(|label| &*label.name);
        name.filter(|name| !name.is_empty())
    }

    pub fn note(&self, root: &Path) -> Option<&str> {
        let note = self.of(root).map(|label| &*label.note);
        note.filter(|note| !note.is_empty())
    }

    pub fn used(&self, root: &Path) -> u64 {
        self.of(root).map_or(0, |label| label.used)
    }

    pub fn unread(&self, root: &Path) -> bool {
        self.of(root).is_some_and(|label| label.unread)
    }

    /// Change it here now and in the file soon.
    pub fn edit(&mut self, root: &Path, change: Edit) {
        edit(&mut self.entries, root, &change);
        if matches!(change, Edit::Text { .. }) {
            // Somebody typed it and has to hear when it is not kept.
            self.failed = None;
        }
        self.edits.push((root.to_owned(), change));
    }

    /// Write what is left when the window closes.
    pub fn finish(&mut self) -> Result<(), String> {
        let edits = std::mem::take(&mut self.edits);
        match &self.dir {
            Some(dir) if !edits.is_empty() => {
                let typed = |(_, change): &(_, Edit)| matches!(change, Edit::Text { .. });
                let typed = edits.iter().any(typed);
                match save(dir, &edits, now()) {
                    Err(e) if typed => return Err(failed(&e)),
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn failed(e: &io::Error) -> String {
    clean(&format!("Cannot keep names and notes · {e}"))
}

impl App {
    /// The name of a worktree in lists: the user's, or its branch.
    pub fn worktree_name(&self, index: usize) -> String {
        let tree = &self.trees[index].tree;
        let own = self.labels.name(&tree.root);
        clean(own.unwrap_or(&tree.branch))
    }

    /// Remember when the user was in a worktree, and not only passed it.
    pub fn note_visit(&mut self) {
        let root = self.trees.get(self.selected).map(|w| &w.tree.root);
        let labels = &mut self.labels;
        let stays = root.is_some_and(|r| labels.visit.as_ref().is_some_and(|v| v.0 == *r));
        if !stays {
            // It was in use until now.
            if let Some((left, _, true)) = labels.visit.take() {
                labels.edit(&left, Edit::Used(now()));
            }
            labels.visit = root.map(|r| (r.clone(), Instant::now(), false));
        } else if let Some((root, since, noted @ false)) = &mut labels.visit
            && since.elapsed() >= VISIT
        {
            *noted = true;
            let root = root.clone();
            labels.edit(&root, Edit::Used(now()));
        }
    }
}

/// Saves the changes of this window and reads those of others.
pub struct LabelsJob {
    dir: PathBuf,
    edits: Edits,
    stamp: Stamp,
}

pub struct Saved {
    /// None when the file is the one read before.
    entries: Option<io::Result<Entries>>,
    stamp: Stamp,
    /// How many edits were in the request.
    saved: usize,
}

impl Job for LabelsJob {
    type Reply = Saved;
    const PACE: Pace = Pace::fixed(Duration::from_secs(1));

    fn visible(app: &App) -> Option<Self> {
        Some(Self {
            dir: app.labels.dir.clone()?,
            edits: if app.labels.failed.is_some_and(|at| at.elapsed() < RETRY) {
                vec![]
            } else {
                app.labels.edits.clone()
            },
            stamp: app.labels.stamp,
        })
    }

    fn read(self) -> Saved {
        // Taken first, so that a later replacement is read next time.
        let mut now_at = stamp(&self.dir);
        let entries = if !self.edits.is_empty() {
            let saved = save(&self.dir, &self.edits, now());
            now_at = None;
            Some(saved)
        } else if now_at != self.stamp {
            Some(load(&self.dir))
        } else {
            None
        };
        Saved {
            entries,
            stamp: now_at,
            saved: self.edits.len(),
        }
    }

    fn apply(reply: Saved, app: &mut App) -> bool {
        let labels = &mut app.labels;
        labels.stamp = reply.stamp;
        match reply.entries {
            None => false,
            Some(Ok(mut entries)) => {
                labels.edits.drain(..reply.saved.min(labels.edits.len()));
                labels.failed = None;
                for (path, change) in &labels.edits {
                    edit(&mut entries, path, change);
                }
                let changed = entries != labels.entries;
                labels.entries = entries;
                changed
            }
            Some(Err(e)) => {
                // The file stays as it is. It may be of use to its owner. The
                // changes wait until it can be written again.
                latest(&mut labels.edits);
                if labels.failed.replace(Instant::now()).is_some() {
                    return false;
                }
                app.error = Some(failed(&e));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests;
