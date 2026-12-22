//! What was done from the phone, one line each, for the user to look back at.
use crate::state_file::Directory;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const NAME: &str = "telegram.log";
/// Then a new file begins, and one earlier file is kept.
const LIMIT: u64 = 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    pub at_ms: u64,
    pub chat: i64,
    pub action: String,
    pub detail: String,
    /// Why it was refused or failed.
    pub problem: Option<String>,
}

/// An action that cannot be written down is not done.
pub fn write(dir: &Path, entry: &Entry) -> Result<()> {
    let _lock = Directory::private(dir)?.lock()?;
    let path = dir.join(NAME);
    let size = path.symlink_metadata().map_or(0, |m| m.len());
    if size > LIMIT {
        fs::rename(&path, dir.join(format!("{NAME}.1")))?;
    }
    let mut file = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)?;
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    file.write_all(&line)?;
    Ok(())
}

/// The last entries, oldest first.
pub fn last(dir: &Path, count: usize) -> Result<Vec<Entry>> {
    let mut file = match File::open(dir.join(NAME)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let start = file.metadata()?.len().saturating_sub(256 * 1024);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![];
    file.take(LIMIT).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // The first line may be cut, and then it does not parse.
    let entries: Vec<Entry> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let skip = entries.len().saturating_sub(count);
    Ok(entries.into_iter().skip(skip).collect())
}

#[cfg(test)]
#[test]
fn the_last_entries_come_back_in_order() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("state");
    assert!(last(&dir, 5).unwrap().is_empty());
    for i in 0..4 {
        let entry = Entry {
            at_ms: i,
            chat: 5,
            action: "send".into(),
            detail: "two\nlines".into(),
            problem: None,
        };
        write(&dir, &entry).unwrap();
    }
    let found = last(&dir, 2).unwrap();
    assert_eq!(found.iter().map(|e| e.at_ms).collect::<Vec<_>>(), [2, 3]);
}
