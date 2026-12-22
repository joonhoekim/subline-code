//! Ignored files that stay out of a worktree whose commits come from a fork.
//! They can hold secrets, and the code beside them is from somebody the
//! project gives no access. A mark in Git's private folder of the worktree
//! remembers them until the user has them copied.
pub mod dialog;

use crate::{
    forge::links::git_dir,
    include::{self, Plan},
    project_settings::Settings,
    state_file::{Directory, StateFile},
};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Names the checkout that has the files. A bare project has none of its own.
const MARK: StateFile = StateFile {
    name: "slc-held-files",
    label: "Files left out",
    limit: 64 * 1024,
};

/// Names shown one by one.
const MOST: usize = 20;

pub fn mark(root: &Path, plan: &Plan) -> Result<(), String> {
    let write = || {
        let dir = Directory::config(&git_dir(root)?)?.lock()?;
        MARK.write(&dir, plan.from().as_os_str().as_bytes())
    };
    write().map_err(|e| e.to_string())
}

/// The checkout with the files that were left out of this one.
pub fn source(root: &Path) -> Result<Option<PathBuf>, String> {
    // Only a linked worktree was ever made for something.
    if !root.join(".git").is_file() {
        return Ok(None);
    }
    let read = git_dir(root).and_then(|dir| MARK.read(&dir));
    let from = read.map_err(|e| e.to_string())?;
    Ok(from.map(|bytes| PathBuf::from(OsStr::from_bytes(&bytes))))
}

/// What a copy would add now. The patterns are those of today.
pub fn plan(from: &Path, settings: &Settings) -> Result<Plan, String> {
    include::plan(from, settings.copy())
}

/// They are there now, so nothing asks again.
pub fn clear(root: &Path) -> Result<(), String> {
    let remove = || fs::remove_file(git_dir(root)?.join(MARK.name));
    remove().map_err(|e| format!("The files are copied, but will be offered again · {e}"))
}

/// The files by name, for whoever decides.
pub fn names(plan: &Plan) -> Vec<String> {
    let files = plan.files();
    let shown = files.iter().take(MOST);
    let mut names: Vec<_> = shown
        .map(|path| crate::sessions::clean(&path.to_string_lossy()))
        .collect();
    if files.len() > MOST {
        names.push(format!("and {} more", files.len() - MOST));
    }
    names
}

#[cfg(test)]
mod tests;
