//! The branches to choose from: local ones first, the latest work on top.
use super::{config::Config, short};
use crate::changes::repo;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// More would only be searched, never scrolled.
const MOST: &str = "--count=20000";

#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    /// Such as refs/heads/topic.
    pub full: String,
    pub tip: String,
    /// "3 days ago"
    pub age: String,
    /// Another worktree has it checked out.
    pub place: Option<PathBuf>,
    /// The name here for a branch of a remote.
    pub local: Option<String>,
}

impl Branch {
    pub fn name(&self) -> &str {
        short(&self.full)
    }
}

/// The checked out branch of each worktree.
fn places(root: &Path) -> Result<HashMap<String, PathBuf>, String> {
    let bytes = repo::read(root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut found = HashMap::new();
    let mut path = PathBuf::new();
    for field in bytes.split(|&b| b == 0) {
        if let Some(p) = field.strip_prefix(b"worktree ") {
            path = OsStr::from_bytes(p).into();
        } else if let Some(branch) = field.strip_prefix(b"branch ") {
            let branch = String::from_utf8_lossy(branch).into_owned();
            found.insert(branch, path.clone());
        }
    }
    Ok(found)
}

pub fn read(root: &Path) -> Result<Vec<Branch>, String> {
    let config = Config::read(root)?;
    let mut places = places(root)?;
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        MOST,
        "--format=%(refname)%00%(objectname)%00%(committerdate:relative)%00%(symref)%00%(upstream)",
        "refs/heads",
        "refs/remotes",
    ];
    let bytes = repo::read(root, &args)?;
    let text = String::from_utf8_lossy(&bytes);
    let (mut own, mut remote, mut followed) = (vec![], vec![], HashSet::new());
    for line in text.lines() {
        let fields: Vec<_> = line.split('\0').collect();
        let [full, tip, age, "", upstream] = fields[..] else {
            continue;
        };
        let mut branch = Branch {
            full: full.into(),
            tip: tip.into(),
            age: age.into(),
            place: places.remove(full),
            local: None,
        };
        if full.starts_with("refs/heads/") {
            let source = config.source(upstream);
            if source.is_some_and(|(_, name)| name == short(full)) {
                followed.insert(upstream.to_owned());
            }
            own.push(branch);
        } else if let Some((_, name)) = config.source(full) {
            branch.local = Some(name);
            remote.push(branch);
        }
    }
    // The local branch stands for the remote one it follows.
    remote.retain(|b| !followed.contains(&b.full));
    own.extend(remote);
    Ok(own)
}
