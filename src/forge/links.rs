//! Issues and pull requests a worktree belongs to. They are in Git's private
//! folder of that worktree, so they move and disappear with it, and a new
//! worktree at the same path starts without them.
use crate::state_file::{Directory, StateFile};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use subline_forge::{Link, Reference, link::What};

const LINKS: StateFile = StateFile {
    name: "slc-links.json",
    label: "Links",
    limit: 256 * 1024,
};

const MOST: usize = 50;

/// `.git` itself, or the folder that the `.git` file of a linked worktree
/// names.
pub(crate) fn git_dir(root: &Path) -> io::Result<PathBuf> {
    let marker = root.join(".git");
    if marker.is_dir() {
        return Ok(marker);
    }
    let missing = || io::Error::other("Links need a Git worktree");
    let bytes = fs::read(&marker).map_err(|_| missing())?;
    let path = bytes.strip_prefix(b"gitdir: ").ok_or_else(missing)?;
    let path = path.trim_ascii_end();
    let dir = root.join(OsStr::from_bytes(path));
    dir.is_dir().then_some(dir).ok_or_else(missing)
}

pub fn read(root: &Path) -> io::Result<Vec<Link>> {
    let Some(bytes) = LINKS.read(&git_dir(root)?)? else {
        return Ok(vec![]);
    };
    serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::other(format!("Damaged {} · {e}", LINKS.name)))
}

fn edit<T>(root: &Path, change: impl FnOnce(&mut Vec<Link>) -> io::Result<T>) -> io::Result<T> {
    let dir = Directory::config(&git_dir(root)?)?.lock()?;
    let old = read(root)?;
    let mut links = old.clone();
    let result = change(&mut links)?;
    if links != old {
        let text = serde_json::to_vec_pretty(&links)?;
        LINKS.write(&dir, &text)?;
    }
    Ok(result)
}

/// The link for `#12`, `!12` or an address in a checkout. A number in a fork
/// means the repository it came from. Without the network it means the fork.
pub fn resolve(root: &Path, reference: Reference) -> Result<Link, String> {
    Link::resolve(reference, || {
        let client = super::client(root).map_err(|e| e.to_string())?;
        Ok(client.clone().settle().unwrap_or(client).repo)
    })
}

/// The stored link that a number or an address names. Uses no network.
pub fn find(root: &Path, reference: &Reference) -> io::Result<Link> {
    let links = read(root)?;
    let mut found = links.into_iter().filter(|link| match reference {
        Reference::Number(n) => link.number == Some(*n),
        Reference::Pull(n) => link.number == Some(*n) && link.what != What::Issue,
        Reference::Address(address) => link.same(address),
    });
    let link = found.next();
    let link = link.ok_or_else(|| io::Error::other("This worktree has no such link"))?;
    match found.next() {
        Some(_) => Err(io::Error::other(
            "Several links have this number. Use the address",
        )),
        None => Ok(link),
    }
}

/// False when it was there already. An issue that turned out to be a pull
/// request replaces its first form.
pub fn add(root: &Path, link: Link) -> io::Result<bool> {
    edit(root, |links| {
        if let Some(old) = links.iter_mut().find(|l| l.same(&link)) {
            if link.what != What::Number {
                *old = link;
            }
            return Ok(false);
        }
        if links.len() >= MOST {
            return Err(io::Error::other(format!(
                "A worktree can have {MOST} links. Remove one first"
            )));
        }
        links.push(link);
        Ok(true)
    })
}

/// False when there was no such link.
pub fn remove(root: &Path, link: &Link) -> io::Result<bool> {
    edit(root, |links| {
        let before = links.len();
        links.retain(|l| !l.same(link));
        Ok(links.len() < before)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git;

    #[test]
    fn links_belong_to_one_worktree_and_leave_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let side = temp.path().join("side");
        let add_side = ["worktree", "add", "-q", "--detach", "../side"];
        git(&root, &add_side);
        let link = |text: &str| Link::parse(text).unwrap();
        let issue = link("https://github.com/o/r/issues/7");
        assert!(add(&side, issue.clone()).unwrap());
        assert!(!add(&side, link("https://github.com/o/r/pull/7")).unwrap());
        assert_eq!(
            read(&side).unwrap(),
            [link("https://github.com/o/r/pull/7")]
        );
        assert!(read(&root).unwrap().is_empty());
        git(&root, &["worktree", "move", "../side", "../moved"]);
        let moved = temp.path().join("moved");
        assert_eq!(read(&moved).unwrap().len(), 1);
        assert!(remove(&moved, &issue).unwrap());
        assert!(!remove(&moved, &issue).unwrap());
        assert!(add(&moved, issue).unwrap());
        git(&root, &["worktree", "remove", "../moved"]);
        git(&root, &add_side);
        assert!(read(&side).unwrap().is_empty());
        assert!(read(temp.path()).is_err());
    }
}
