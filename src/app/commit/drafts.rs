//! Commit messages that are not used yet, by checkout. They survive a restart
//! and a crash, and the last window that edits one wins.
use crate::{
    App,
    background::{Job, Pace},
    sessions::clean,
    state_file::{Directory, StateFile},
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FILE: StateFile = StateFile {
    name: "commit-drafts.json",
    label: "Commit drafts",
    limit: 4 * 1024 * 1024,
};
/// Drafts of removed checkouts would otherwise stay for ever.
const MOST: usize = 300;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// Bytes, because a path need not be text.
    root: Vec<u8>,
    at: u64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amend: Option<Amend>,
}

/// An edited message for the commit that was the last one then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Amend {
    pub head: String,
    pub message: String,
}

impl Draft {
    pub fn new(root: &Path, message: String, amend: Option<Amend>) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            root: root.as_os_str().as_bytes().to_vec(),
            at: now.map_or(0, |t| t.as_millis() as u64),
            message,
            amend,
        }
    }

    fn is_empty(&self) -> bool {
        self.message.trim().is_empty() && self.amend.is_none()
    }
}

fn all(dir: &Path) -> io::Result<Vec<Draft>> {
    match FILE.read(dir)? {
        Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
        None => Ok(vec![]),
    }
}

pub fn load(dir: &Path, root: &Path) -> io::Result<Option<Draft>> {
    let root = root.as_os_str().as_bytes();
    Ok(all(dir)?.into_iter().find(|d| d.root == root))
}

pub fn save(dir: &Path, drafts: Vec<Draft>) -> io::Result<()> {
    let dir = Directory::private(dir)?.lock()?;
    let mut kept = all(dir.path())?;
    for draft in drafts {
        // A save that started earlier may get the lock later.
        if kept.iter().any(|d| d.root == draft.root && d.at > draft.at) {
            continue;
        }
        kept.retain(|d| d.root != draft.root);
        if !draft.is_empty() {
            kept.push(draft);
        }
    }
    kept.sort_by_key(|d| std::cmp::Reverse(d.at));
    kept.truncate(MOST);
    let mut bytes = serde_json::to_vec(&kept)?;
    while bytes.len() as u64 > FILE.limit && kept.pop().is_some() {
        bytes = serde_json::to_vec(&kept)?;
    }
    FILE.write(&dir, &bytes)
}

/// Saves what was typed about a second ago.
pub struct SaveJob {
    dir: PathBuf,
    drafts: Vec<Draft>,
    edits: Vec<(PathBuf, u64)>,
}

impl Job for SaveJob {
    type Reply = (Vec<(PathBuf, u64)>, Option<String>);
    const PACE: Pace = Pace::fixed(Duration::from_secs(1));

    fn visible(app: &App) -> Option<Self> {
        let dir = app.commits.store.clone()?;
        let (drafts, edits): (Vec<_>, Vec<_>) = app.commits.unsaved().unzip();
        (!drafts.is_empty()).then_some(Self { dir, drafts, edits })
    }

    fn read(self) -> Self::Reply {
        let result = save(&self.dir, self.drafts);
        (self.edits, result.err().map(|e| e.to_string()))
    }

    fn apply((edits, error): Self::Reply, app: &mut App) -> bool {
        for (root, edit) in edits {
            app.commits.saved(&root, edit);
        }
        if let Some(error) = &error {
            app.error = Some(format!("Commit message not saved · {}", clean(error)));
        }
        error.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn each_checkout_keeps_its_own_newest_draft_and_an_empty_one_is_removed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        let (a, b) = (Path::new("/a"), Path::new(OsStr::from_bytes(b"/b\xff")));
        assert_eq!(load(&dir, a).unwrap(), None);
        assert!(!dir.exists());
        let old = Draft::new(a, "old".into(), None);
        let mut new = Draft::new(a, "새 글\n\nbody".into(), None);
        new.at += 10;
        save(&dir, vec![new.clone(), Draft::new(b, "b".into(), None)]).unwrap();
        save(&dir, vec![old]).unwrap();
        assert_eq!(load(&dir, a).unwrap(), Some(new.clone()));
        assert_eq!(load(&dir, b).unwrap().unwrap().message, "b");
        new.message.clear();
        save(&dir, vec![new]).unwrap();
        assert_eq!(load(&dir, a).unwrap(), None);
        assert!(load(&dir, b).unwrap().is_some());
        // A file this version cannot read is not replaced.
        FILE.write(&Directory::private(&dir).unwrap(), b"{}")
            .unwrap();
        assert!(save(&dir, vec![Draft::new(a, "x".into(), None)]).is_err());
        assert_eq!(FILE.read(&dir).unwrap().unwrap(), b"{}");
    }
}
