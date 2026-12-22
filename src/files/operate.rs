//! Changes to files and folders that the user asked for in the tree. They run
//! on a thread and name paths, never rows. Nothing here replaces a file that
//! exists: the system decides that in one step, so a file that another program
//! creates at the same moment stays too.
use super::check_path;
use crate::changes::act::{Trash, changed_since};
use nix::libc;
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, symlink},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    Create {
        path: PathBuf,
        directory: bool,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Duplicate {
        from: PathBuf,
        to: PathBuf,
    },
    Delete {
        path: PathBuf,
        directory: bool,
        /// When the user agreed to lose it for good. What changed after that
        /// stays, because nobody has seen it.
        permanent: Option<SystemTime>,
    },
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// It could not go to the trash and is untouched.
    Trash(String),
    Other(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Other(e.to_string())
    }
}

/// The path a typed name stands for. A slash makes folders on the way.
pub fn target(folder: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim().trim_end_matches('/');
    if name.is_empty() {
        return Err("Enter a name".into());
    }
    if name.starts_with('/') {
        return Err("Enter a name inside this folder".into());
    }
    let mut path = folder.to_owned();
    for part in name.split('/') {
        let mut parts = Path::new(part).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Err(format!("“{part}” cannot be a name"));
        }
        if part.eq_ignore_ascii_case(".git") {
            return Err("The name .git belongs to Git".into());
        }
        if part.len() > 255 {
            return Err("The name is too long".into());
        }
        path.push(part);
    }
    Ok(path)
}

/// A free name for a copy, as far as the names in `taken` tell.
pub fn copy_name(name: &str, directory: bool, taken: impl Fn(&str) -> bool) -> String {
    let dot = name.rfind('.').filter(|&at| at > 0 && !directory);
    let (stem, end) = name.split_at(dot.unwrap_or(name.len()));
    (1..)
        .map(|n| match n {
            1 => format!("{stem} copy{end}"),
            _ => format!("{stem} copy {n}{end}"),
        })
        .find(|name| !taken(name))
        .expect("some number is free")
}

fn exists(path: &Path) -> io::Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    io::Error::other(format!("{name} already exists"))
}

fn same(a: &Path, b: &Path) -> bool {
    let id = |path: &Path| path.symlink_metadata().map(|m| (m.dev(), m.ino())).ok();
    id(a).is_some() && id(a) == id(b)
}

/// Rename in one step that fails when the new name is taken.
fn exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let name = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
    let (old, new) = (name(from)?, name(to)?);
    // SAFETY: both are paths that end with a zero byte and outlive the call.
    #[cfg(target_os = "linux")]
    let code = unsafe {
        let (here, only) = (libc::AT_FDCWD, libc::RENAME_NOREPLACE);
        libc::syscall(
            libc::SYS_renameat2,
            here,
            old.as_ptr(),
            here,
            new.as_ptr(),
            only,
        ) as i32
    };
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    let code = unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) };
    if code == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // Another case of the same name, where the file system ignores case.
        Some(libc::EEXIST) if same(from, to) && from.parent() == to.parent() => {
            fs::rename(from, to)
        }
        Some(libc::EEXIST) => Err(exists(to)),
        // Some network file systems do not know this request.
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => {
            if to.symlink_metadata().is_ok() {
                return Err(exists(to));
            }
            fs::rename(from, to)
        }
        _ => Err(error),
    }
}

/// Make the folders above a new path. None of them may be a link, which could
/// lead out of the worktree.
fn prepare(path: &Path) -> io::Result<&Path> {
    let parent = path.parent().ok_or_else(|| io::Error::other("No folder"))?;
    let near = parent.ancestors().find(|p| p.symlink_metadata().is_ok());
    check_path(near.unwrap_or(parent))?;
    fs::create_dir_all(parent)?;
    check_path(parent)?;
    Ok(parent)
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    if meta.is_file() {
        return fs::copy(from, to).map(drop);
    }
    if !meta.is_dir() {
        let name = from.file_name().unwrap_or_default().to_string_lossy();
        return Err(io::Error::other(format!(
            "{name} is not a file or a folder"
        )));
    }
    fs::create_dir(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        copy(&item.path(), &to.join(item.file_name()))?;
    }
    fs::set_permissions(to, meta.permissions())
}

/// Whether something at or below a path changed after that time.
fn newer(path: &Path, asked: SystemTime) -> io::Result<bool> {
    if changed_since(path, asked) {
        return Ok(true);
    }
    if path.symlink_metadata()?.is_dir() {
        for item in fs::read_dir(path)? {
            if newer(&item?.path(), asked)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn delete(
    path: &Path,
    directory: bool,
    permanent: Option<SystemTime>,
    trash: Option<&Trash>,
) -> Result<(), Failure> {
    check_path(path)?;
    if path.symlink_metadata()?.is_dir() != directory {
        return Err(Failure::Other("Something else has this name now".into()));
    }
    if let Some(asked) = permanent {
        if newer(path, asked)? {
            return Err(Failure::Other("It changed meanwhile and was kept".into()));
        }
        let gone = if directory {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        return gone.map_err(Failure::from);
    }
    let trash = trash.ok_or_else(|| Failure::Trash("No program for the trash found".into()))?;
    let result = trash.put(&[path.to_owned()]);
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    Err(Failure::Trash(
        result.err().unwrap_or_else(|| "It is still there".into()),
    ))
}

impl Operation {
    /// The word for the time it takes.
    pub fn progress(&self) -> &'static str {
        match self {
            Self::Create { .. } => "Creating…",
            Self::Rename { .. } => "Renaming…",
            Self::Duplicate { .. } => "Copying…",
            Self::Delete { .. } => "Deleting…",
        }
    }

    pub fn run(&self, trash: Option<&Trash>) -> Result<(), Failure> {
        match self {
            Self::Create { path, directory } => {
                prepare(path)?;
                let made = if *directory {
                    fs::create_dir(path)
                } else {
                    File::create_new(path).map(drop)
                };
                made.map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => exists(path),
                    _ => e,
                })?;
            }
            Self::Rename { from, to } => {
                check_path(from)?;
                if to != from && to.starts_with(from) {
                    return Err(Failure::Other("A folder cannot move into itself".into()));
                }
                prepare(to)?;
                exclusive(from, to)?;
            }
            Self::Duplicate { from, to } => {
                check_path(from)?;
                if to.starts_with(from) {
                    return Err(Failure::Other("A folder cannot hold its own copy".into()));
                }
                let parent = prepare(to)?;
                if to.symlink_metadata().is_ok() {
                    return Err(exists(to).into());
                }
                // The copy gets its name once it is complete.
                let work = tempfile::Builder::new()
                    .prefix(".slc-copy-")
                    .tempdir_in(parent)?;
                let part = work.path().join("copy");
                copy(from, &part)?;
                exclusive(&part, to)?;
            }
            Self::Delete {
                path,
                directory,
                permanent,
            } => delete(path, *directory, *permanent, trash)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, time::Duration};

    fn folder() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        (dir, root)
    }

    fn text(result: Result<(), Failure>) -> String {
        match result.unwrap_err() {
            Failure::Trash(e) | Failure::Other(e) => e,
        }
    }

    #[test]
    fn names_stay_below_the_folder_and_copies_get_a_free_one() {
        let at = |name| target(Path::new("/a"), name);
        assert_eq!(at(" b/c d.rs "), Ok("/a/b/c d.rs".into()));
        assert_eq!(at("new/"), Ok("/a/new".into()));
        for bad in [
            "", " ", "/", "/etc", "..", "b/../c", "b//c", ".", ".git/x", "x/.GIT",
        ] {
            assert!(at(bad).is_err(), "{bad}");
        }
        assert!(at(&"x".repeat(256)).is_err());
        let name =
            |name, directory, taken: &[&str]| copy_name(name, directory, |n| taken.contains(&n));
        assert_eq!(name("a.tar.gz", false, &[]), "a.tar copy.gz");
        assert_eq!(name("a.rs", false, &["a copy.rs"]), "a copy 2.rs");
        assert_eq!(name(".env", false, &[]), ".env copy");
        assert_eq!(name("v1.2", true, &[]), "v1.2 copy");
    }

    #[test]
    fn nothing_that_exists_is_replaced() {
        let (_dir, root) = folder();
        let (a, b) = (root.join("a"), root.join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        for op in [
            Operation::Create {
                path: b.clone(),
                directory: false,
            },
            Operation::Create {
                path: b.clone(),
                directory: true,
            },
            Operation::Rename {
                from: a.clone(),
                to: b.clone(),
            },
            Operation::Duplicate {
                from: a.clone(),
                to: b.clone(),
            },
            Operation::Rename {
                from: a.clone(),
                to: root.join("empty"),
            },
        ] {
            assert!(text(op.run(None)).ends_with("already exists"), "{op:?}");
        }
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
    }

    #[test]
    fn files_and_folders_are_made_renamed_and_copied_whole() {
        let (_dir, root) = folder();
        let run = |op: Operation| op.run(None).unwrap();
        let script = root.join("one/two/run.sh");
        run(Operation::Create {
            path: script.clone(),
            directory: false,
        });
        fs::write(&script, "echo").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        symlink("run.sh", root.join("one/two/link")).unwrap();
        run(Operation::Duplicate {
            from: root.join("one"),
            to: root.join("copy"),
        });
        let copied = root.join("copy/two/run.sh");
        assert_eq!(fs::read_to_string(&copied).unwrap(), "echo");
        assert_eq!(copied.metadata().unwrap().mode() & 0o777, 0o755);
        assert_eq!(
            fs::read_link(root.join("copy/two/link")).unwrap(),
            Path::new("run.sh")
        );
        run(Operation::Rename {
            from: root.join("copy"),
            to: root.join("deep/er/name"),
        });
        assert!(root.join("deep/er/name/two/run.sh").is_file() && !root.join("copy").exists());
        for (from, to) in [("one", "one/two/one"), ("deep", "deep/er/deep")] {
            let (from, to) = (root.join(from), root.join(to));
            let op = Operation::Duplicate {
                from: from.clone(),
                to: to.clone(),
            };
            assert!(op.run(None).is_err());
            assert!(Operation::Rename { from, to }.run(None).is_err());
        }
    }

    #[test]
    fn a_link_on_the_way_never_leads_out_of_the_worktree() {
        let (_dir, root) = folder();
        let (_other, outside) = folder();
        symlink(&outside, root.join("way")).unwrap();
        fs::write(root.join("a"), "").unwrap();
        let to = root.join("way/new/b");
        for op in [
            Operation::Create {
                path: to.clone(),
                directory: false,
            },
            Operation::Rename {
                from: root.join("a"),
                to,
            },
        ] {
            assert!(op.run(None).is_err());
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[test]
    fn deleting_needs_the_same_kind_and_nothing_newer_than_the_answer() {
        let (_dir, root) = folder();
        let path = root.join("folder");
        fs::create_dir_all(path.join("sub")).unwrap();
        fs::write(path.join("sub/file"), "seen").unwrap();
        let delete = |directory, permanent| {
            let path = path.clone();
            Operation::Delete {
                path,
                directory,
                permanent,
            }
            .run(None)
        };
        assert!(matches!(delete(true, None), Err(Failure::Trash(_))));
        let later = SystemTime::now() + Duration::from_secs(60);
        assert!(text(delete(false, Some(later))).contains("Something else"));
        let before = SystemTime::now() - Duration::from_secs(60);
        assert!(text(delete(true, Some(before))).contains("kept"));
        assert!(path.join("sub/file").exists());
        delete(true, Some(later)).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn the_trash_gets_the_whole_path_and_a_refusal_leaves_the_file() {
        let (_dir, root) = folder();
        let (_bin, bin) = folder();
        let program = bin.join("trash");
        let path = root.join("-rf a");
        let script = |body: &str| {
            fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let trash = Trash {
            program: program.clone(),
            args: vec![],
        };
        let op = Operation::Delete {
            path: path.clone(),
            directory: false,
            permanent: None,
        };
        fs::write(&path, "kept").unwrap();
        script("echo full >&2; exit 1");
        assert_eq!(op.run(Some(&trash)), Err(Failure::Trash("full".into())));
        assert_eq!(fs::read_to_string(&path).unwrap(), "kept");
        script(&format!("mv -- \"$1\" '{}'", bin.join("gone").display()));
        op.run(Some(&trash)).unwrap();
        assert_eq!(fs::read_to_string(bin.join("gone")).unwrap(), "kept");
    }
}
