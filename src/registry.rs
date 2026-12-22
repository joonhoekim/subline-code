//! The shared list stores project roots only. Tabs and selections belong to a window.
use crate::{cli, projects, tasks};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const LIST: &str = "projects";

fn state() -> io::Result<PathBuf> {
    let dir = tasks::state_dir().map_err(io::Error::other)?;
    if !dir.is_absolute() {
        return Err(io::Error::other("Expected an absolute state directory"));
    }
    Ok(dir)
}

/// Polling this file never opens a checkout or runs Git.
pub fn read() -> io::Result<Vec<PathBuf>> {
    load(&state()?)
}

fn load(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let bytes = match fs::read(dir.join(LIST)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    // Unix paths can contain newlines and non-UTF-8 bytes.
    bytes
        .split(|&b| b == 0)
        .filter(|b| !b.is_empty())
        .map(|bytes| {
            let path = PathBuf::from(OsStr::from_bytes(bytes));
            if !path.is_absolute() {
                return Err(io::Error::other("Invalid path in the project list"));
            }
            Ok(path)
        })
        .collect()
}

fn edit(dir: &Path, change: impl FnOnce(&mut Vec<PathBuf>)) -> io::Result<Vec<PathBuf>> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // The directory stays in place when the file is replaced. Hold its lock
    // through the read and rename so independent windows cannot lose updates.
    let lock = File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(dir)?;
    if lock.metadata()?.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "Use a private state directory (mode 0700)",
        ));
    }
    lock.lock()?;
    let old = load(dir)?;
    let mut paths = old.clone();
    change(&mut paths);
    if paths != old {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        for path in &paths {
            file.write_all(path.as_os_str().as_bytes())?;
            file.write_all(&[0])?;
        }
        file.as_file().sync_all()?;
        file.persist(dir.join(LIST))?;
    }
    Ok(paths)
}

fn project(path: &Path) -> io::Result<PathBuf> {
    if !path.is_dir() {
        return Err(io::Error::other("Expected a project directory"));
    }
    let (active, trees) = cli::discover(path)?;
    Ok(trees[active].project.clone())
}

/// Discover all input directories before taking the lock. Never persist
/// part of an invalid launch or let an implicit default replace another window's list.
pub fn extend(paths: &[PathBuf], only_if_empty: bool) -> io::Result<Vec<PathBuf>> {
    extend_in(&state()?, paths, only_if_empty)
}

fn extend_in(dir: &Path, paths: &[PathBuf], only_if_empty: bool) -> io::Result<Vec<PathBuf>> {
    let projects = paths
        .iter()
        .map(|p| project(p))
        .collect::<io::Result<Vec<_>>>()?;
    merge(dir, projects, only_if_empty)
}

// A checkout may disappear between scanning and confirmation. Never replace
// a selected repository with a plain folder or a newly enclosing project.
pub fn import(selected: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let found = projects::direct(selected);
    for path in selected {
        if !found.iter().any(|t| t.git && &t.project == path) {
            return Err(io::Error::other(format!(
                "Repository changed · {}",
                path.display()
            )));
        }
    }
    merge(&state()?, selected.to_vec(), false)
}

fn merge(dir: &Path, projects: Vec<PathBuf>, only_if_empty: bool) -> io::Result<Vec<PathBuf>> {
    edit(dir, |list| {
        if !only_if_empty || list.is_empty() {
            for root in projects {
                if !list.contains(&root) {
                    list.push(root);
                }
            }
        }
    })
}

pub fn add(path: &Path) -> io::Result<Vec<PathBuf>> {
    extend(&[path.to_owned()], false)
}

/// The folder picker selects an exact directory, including within a checkout.
/// A linked checkout still registers its main project as usual.
pub fn add_folder(path: &Path) -> io::Result<Vec<PathBuf>> {
    add_folder_in(&state()?, path)
}

fn add_folder_in(dir: &Path, path: &Path) -> io::Result<Vec<PathBuf>> {
    if !path.is_dir() {
        return Err(io::Error::other("Expected a project directory"));
    }
    let path = if projects::is_checkout(path) {
        project(path)?
    } else {
        path.canonicalize()?
    };
    merge(dir, vec![path], false)
}

pub fn remove(path: &Path) -> io::Result<Vec<PathBuf>> {
    remove_in(&state()?, path)
}

fn remove_in(dir: &Path, path: &Path) -> io::Result<Vec<PathBuf>> {
    // Missing checkouts must still be removable by their stored path.
    let exact = match path.canonicalize() {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::path::absolute(path)?,
        Err(e) => return Err(e),
    };
    let root = project(&exact).ok();
    edit(dir, |list| {
        // Prefer an exact match if a listed folder now belongs to another project.
        if list.contains(&exact) {
            list.retain(|p| p != &exact);
        } else if let Some(root) = root {
            list.retain(|p| p != &root);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    #[test]
    fn a_folder_picked_inside_a_checkout_keeps_its_own_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dir = root.join("state");
        let repo = root.join("main");
        let nested = repo.join("new");
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .arg(&repo)
                .status()
                .unwrap()
                .success()
        );
        fs::create_dir(&nested).unwrap();
        add_folder_in(&dir, &repo).unwrap();
        add_folder_in(&dir, &nested).unwrap();
        add_folder_in(&dir, &nested).unwrap();
        let saved = load(&dir).unwrap();
        assert_eq!(saved, [repo.clone(), nested.clone()]);
        let app = crate::App::from_paths(saved, true).unwrap();
        let i = app.index_at(&nested).unwrap();
        assert_eq!(app.trees[i].tree.root, nested);
        assert!(!app.trees[i].tree.git);
        assert_eq!(remove_in(&dir, &nested).unwrap(), [repo]);
        assert!(nested.is_dir());
    }

    #[test]
    fn independent_writers_keep_both_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        assert!(load(&dir).unwrap().is_empty());
        assert!(!dir.exists());
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            for name in ["one", "two"] {
                let (dir, barrier) = (&dir, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    edit(dir, |paths| paths.push(dir.join(name))).unwrap();
                });
            }
        });
        let mut paths = load(&dir).unwrap();
        paths.sort();
        assert_eq!(paths, [dir.join("one"), dir.join("two")]);
    }

    #[test]
    fn polling_preserves_missing_and_non_utf8_paths_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let paths = vec![
            dir.join("line\nbreak"),
            dir.join(OsStr::from_bytes(b"\xff")),
        ];
        edit(&dir, |list| list.extend(paths.clone())).unwrap();
        assert_eq!(load(&dir).unwrap(), paths);
        edit(&dir, Vec::clear).unwrap();
        assert!(load(&dir).unwrap().is_empty());
    }

    #[test]
    fn discovered_checkouts_and_registrations_have_independent_lifetimes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dir = base.join("state");
        let parent = base.join("parent");
        let child = parent.join("project");
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .arg(&child)
                .status()
                .unwrap()
                .success()
        );
        let only_parent = std::slice::from_ref(&parent);
        let initial = extend_in(&dir, only_parent, false).unwrap();
        let trees = projects::discover(&initial);
        assert_eq!(trees.len(), 2);
        assert_eq!(load(&dir).unwrap(), only_parent);
        let both = extend_in(&dir, std::slice::from_ref(&child), false).unwrap();
        assert_eq!(both.len(), 2);
        assert_eq!(projects::discover(&both), trees);
        assert_eq!(remove_in(&dir, &child).unwrap(), only_parent);
        assert_eq!(projects::discover(&load(&dir).unwrap()), trees);
        extend_in(&dir, std::slice::from_ref(&child), false).unwrap();
        let remaining = remove_in(&dir, &parent).unwrap();
        assert_eq!(remaining, [child]);
        let single = projects::discover(&remaining);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].folder, None);
    }

    #[test]
    fn linked_paths_share_one_project_and_removal_preserves_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dir = base.join("state");
        let main = base.join("main");
        let linked = base.join("worktree");
        let nested = linked.join("src");
        let git = |cwd: &Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(cwd)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&base, &["init", "-q", "-b", "main", "main"]);
        git(
            &main,
            &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
        );
        git(&main, &["worktree", "add", "-b", "topic", "../worktree"]);
        fs::create_dir(&nested).unwrap();
        let paths =
            extend_in(&dir, &[nested.clone(), main.clone(), linked.clone()], false).unwrap();
        assert_eq!(paths, [main]);
        assert_eq!(extend_in(&dir, &[base], true).unwrap(), paths);
        assert!(remove_in(&dir, &linked).unwrap().is_empty());
        assert!(nested.is_dir());
        assert!(linked.join(".git").is_file());
    }
}
