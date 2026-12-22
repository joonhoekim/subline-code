//! The texts from a repository's file that the user agreed to run, kept in
//! full in the private state directory. Another text needs another approval.
use crate::state_file::{Directory, StateFile};
use std::{collections::BTreeMap, io, path::Path};

const FILE: StateFile = StateFile {
    name: "approved.json",
    label: "Approvals",
    limit: 1024 * 1024,
};

pub fn read(dir: &Path) -> io::Result<BTreeMap<String, String>> {
    match FILE.read(dir)? {
        Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
        None => Ok(BTreeMap::new()),
    }
}

pub fn add(dir: &Path, key: &str, text: &str) -> Result<(), String> {
    let save = || -> io::Result<()> {
        let dir = Directory::private(dir)?.lock()?;
        // A damaged record grants nothing, so starting over loses nothing.
        let mut all = read(dir.path()).unwrap_or_default();
        all.insert(key.to_owned(), text.to_owned());
        FILE.write(&dir, &serde_json::to_vec_pretty(&all)?)
    };
    save().map_err(|e| format!("Cannot save the approval · {e}"))
}
