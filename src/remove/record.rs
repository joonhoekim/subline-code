//! Removals that Git has started. The entry names the exact folder by device
//! and inode, because only that one may be deleted without Git.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::PathBuf,
};

const FILE: StateFile = StateFile {
    name: "removals.json",
    label: "Removals",
    limit: 1024 * 1024,
};

/// Paths are bytes, since they need not be UTF-8.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Record {
    root: Vec<u8>,
    project: Vec<u8>,
    device: u64,
    inode: u64,
    pub head: String,
    pub branch: Option<String>,
    pub delete_branch: bool,
}

impl Record {
    pub fn project(&self) -> PathBuf {
        OsStr::from_bytes(&self.project).into()
    }

    fn at(&self, root: &Path) -> bool {
        self.root == root.as_os_str().as_bytes()
    }
}

fn failed(e: io::Error) -> String {
    format!("Cannot keep track of the removal · {e}")
}

fn read(state: &Path) -> Result<Vec<Record>, String> {
    let bytes = FILE.read(state).map_err(failed)?;
    bytes.map_or(Ok(vec![]), |b| {
        serde_json::from_slice(&b).map_err(|e| failed(e.into()))
    })
}

fn change(state: &Path, edit: impl FnOnce(&mut Vec<Record>)) -> Result<(), String> {
    let dir = Directory::private(state)
        .and_then(Directory::lock)
        .map_err(failed)?;
    let mut all = read(state)?;
    edit(&mut all);
    let bytes = serde_json::to_vec(&all).map_err(|e| failed(e.into()))?;
    FILE.write(&dir, &bytes).map_err(failed)
}

pub fn find(state: &Path, root: &Path) -> Result<Option<Record>, String> {
    Ok(read(state)?.into_iter().find(|r| r.at(root)))
}

pub fn add(state: &Path, report: &Report, delete_branch: bool) -> Result<(), String> {
    let root = &report.tree.root;
    let (device, inode) = root
        .symlink_metadata()
        .map_or((0, 0), |m| (m.dev(), m.ino()));
    change(state, |all| {
        all.retain(|r| !r.at(root));
        all.push(Record {
            root: root.as_os_str().as_bytes().into(),
            project: report.tree.project.as_os_str().as_bytes().into(),
            device,
            inode,
            head: report.head.clone(),
            branch: report.branch.clone(),
            delete_branch,
        });
    })
}

pub fn remove(state: &Path, root: &Path) -> Result<(), String> {
    if find(state, root)?.is_none() {
        return Ok(());
    }
    change(state, |all| all.retain(|r| !r.at(root)))
}

/// Whether the folder is still the one Git was asked to remove.
pub fn same(record: &Record, root: &Path) -> bool {
    root.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == (record.device, record.inode))
        && !root.join(".git").is_dir()
}

/// Delete what an interrupted removal left behind. This is the only place that
/// deletes a folder without Git, and only one that Git has already dropped.
pub fn leftover(state: &Path, root: &Path) -> Result<(), String> {
    let record = find(state, root)?.ok_or("No removal of this folder was started")?;
    if root.symlink_metadata().is_err() {
        return Ok(());
    }
    let project = record.project();
    let listed = look::entries(&project)?;
    let nested = |e: &look::Entry| e.root != root && e.root.starts_with(root);
    if listed.iter().any(nested) || !same(&record, root) {
        return Err("The folder is not the one Git left behind".into());
    }
    mounts::refuse(root)?;
    if listed.iter().any(|e| e.root == root) {
        // Git still lists it and only misses the .git file, so Git can finish.
        create::run(create::git(&project).args(["worktree", "repair"]))?;
        let mut git = create::git(&project);
        create::run(git.args(["worktree", "remove", "--force", "--"]).arg(root))?;
        return Ok(());
    }
    fs::remove_dir_all(root).map_err(|e| format!("Cannot remove {} · {e}", root.display()))
}
