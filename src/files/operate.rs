//! Changes to files and folders that the user asked for in the tree. They run
//! on a thread and name paths, never rows. Nothing here replaces a file that
//! exists: the system decides that in one step, so a file that another program
//! creates at the same moment stays too.
use super::check_path;
use crate::changes::act::{Trash, changed_since};
use nix::libc;
use std::{
    fs::{self, DirBuilder, File, Permissions},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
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
    /// The user ended a copy. Nothing of it is left.
    Stopped,
    Other(String),
}

/// How far a copy is, and the wish to end it.
#[derive(Debug, Default)]
pub struct Progress {
    copied: AtomicU64,
    stop: AtomicBool,
}

impl Progress {
    pub fn copied(&self) -> u64 {
        self.copied.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn check(&self) -> io::Result<()> {
        if self.stopped() {
            return Err(io::Error::other("Stopped"));
        }
        Ok(())
    }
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

/// Whether both are one entry of a folder, written in another way: a file
/// system that ignores case finds a file by either name. Two hard links of one
/// file are two entries.
fn same(from: &Path, to: &Path) -> bool {
    let id = |path: &Path| path.symlink_metadata().map(|m| (m.dev(), m.ino())).ok();
    let listed = || {
        let mut items = fs::read_dir(to.parent()?).ok()?.flatten();
        Some(items.any(|item| Some(&*item.file_name()) == to.file_name()))
    };
    from.parent() == to.parent()
        && id(from).is_some()
        && id(from) == id(to)
        && listed() == Some(false)
}

/// For a file system that cannot refuse a taken name while it renames. The
/// name is taken with an empty entry first, which only succeeds when it is
/// free, and the rename replaces that entry.
fn reserve(from: &Path, to: &Path) -> io::Result<()> {
    if same(from, to) {
        return fs::rename(from, to);
    }
    let directory = from.symlink_metadata()?.is_dir();
    let made = if directory {
        fs::create_dir(to)
    } else {
        File::create_new(to).map(drop)
    };
    made.map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => exists(to),
        _ => e,
    })?;
    fs::rename(from, to).inspect_err(|_| {
        let _ = if directory {
            fs::remove_dir(to)
        } else {
            fs::remove_file(to)
        };
    })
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
        Some(libc::EEXIST) if same(from, to) => fs::rename(from, to),
        Some(libc::EEXIST) => Err(exists(to)),
        Some(libc::EXDEV) => Err(io::Error::other(
            "That folder is on another disk. Duplicate it there instead",
        )),
        // Some network file systems do not know this request.
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => reserve(from, to),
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

/// Bytes between two looks at whether to go on.
const PIECE: u64 = 8 << 20;

/// `folders` collects the permissions of the copied folders. A folder that
/// nobody may write to could not be filled, moved or cleaned up.
fn copy(
    from: &Path,
    to: &Path,
    folders: &mut Vec<(PathBuf, Permissions)>,
    progress: &Progress,
) -> io::Result<()> {
    progress.check()?;
    let meta = from.symlink_metadata()?;
    if meta.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    if meta.is_file() {
        return copy_file(from, to, progress);
    }
    if !meta.is_dir() {
        return Err(unusual(from));
    }
    DirBuilder::new().mode(0o700).create(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        copy(&item.path(), &to.join(item.file_name()), folders, progress)?;
    }
    folders.push((to.into(), meta.permissions()));
    Ok(())
}

fn unusual(path: &Path) -> io::Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    io::Error::other(format!("{name} is not a file or a folder"))
}

fn copy_file(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    // Something else can take the name meanwhile. A pipe would block here.
    let source = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(from)?;
    let meta = source.metadata()?;
    if !meta.is_file() {
        return Err(unusual(from));
    }
    let mut target = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    loop {
        progress.check()?;
        let size = io::copy(&mut io::Read::take(&source, PIECE), &mut target)?;
        if size == 0 {
            break;
        }
        progress.copied.fetch_add(size, Ordering::Relaxed);
    }
    target.set_permissions(meta.permissions())
}

/// Folders that are searched for a repository before a question is asked.
const SEARCH: usize = 2000;

/// A Git repository at or below a folder. Its history can exist nowhere else.
/// Looks at the folders near the top first, and at a limited number.
pub fn repository(folder: &Path) -> Option<PathBuf> {
    let mut open = std::collections::VecDeque::from([folder.to_owned()]);
    let mut left = SEARCH;
    while let Some(path) = open.pop_front() {
        if path.join(".git").symlink_metadata().is_ok() {
            return Some(path);
        }
        for item in fs::read_dir(&path).into_iter().flatten().flatten() {
            if left > 0 && item.file_type().is_ok_and(|kind| kind.is_dir()) {
                left -= 1;
                open.push_back(item.path());
            }
        }
    }
    None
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
    /// Whether it can take long and leaves nothing when it is stopped.
    pub fn stops(&self) -> bool {
        matches!(self, Self::Duplicate { .. })
    }

    /// The word for the time it takes.
    pub fn progress(&self) -> &'static str {
        match self {
            Self::Create { .. } => "Creating…",
            Self::Rename { .. } => "Renaming…",
            Self::Duplicate { .. } => "Copying…",
            Self::Delete { .. } => "Deleting…",
        }
    }

    pub fn run(&self, trash: Option<&Trash>, progress: &Progress) -> Result<(), Failure> {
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
                let mut folders = vec![];
                let copied = copy(from, &part, &mut folders, progress);
                if progress.stopped() {
                    return Err(Failure::Stopped);
                }
                copied?;
                exclusive(&part, to)?;
                // The deepest come first, while the way to them is still open.
                for (folder, permissions) in folders {
                    if let Some(folder) = super::renamed(&folder, &part, to) {
                        fs::set_permissions(folder, permissions)?;
                    }
                }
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
            Failure::Stopped => "stopped".into(),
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
            assert!(
                text(op.run(None, &Progress::default())).ends_with("already exists"),
                "{op:?}"
            );
        }
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
    }

    #[test]
    fn files_and_folders_are_made_renamed_and_copied_whole() {
        let (_dir, root) = folder();
        let run = |op: Operation| op.run(None, &Progress::default()).unwrap();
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
            assert!(op.run(None, &Progress::default()).is_err());
            assert!(
                Operation::Rename { from, to }
                    .run(None, &Progress::default())
                    .is_err()
            );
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
            assert!(op.run(None, &Progress::default()).is_err());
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
            .run(None, &Progress::default())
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
        assert_eq!(
            op.run(Some(&trash), &Progress::default()),
            Err(Failure::Trash("full".into()))
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "kept");
        script(&format!("mv -- \"$1\" '{}'", bin.join("gone").display()));
        op.run(Some(&trash), &Progress::default()).unwrap();
        assert_eq!(fs::read_to_string(bin.join("gone")).unwrap(), "kept");
    }

    #[test]
    fn two_links_of_one_file_are_two_names() {
        let (_dir, root) = folder();
        let (a, b) = (root.join("a"), root.join("b"));
        fs::write(&a, "text").unwrap();
        fs::hard_link(&a, &b).unwrap();
        for rename in [exclusive, reserve] {
            let error = rename(&a, &b).unwrap_err();
            assert_eq!(error.to_string(), "b already exists");
            assert!(a.exists() && b.exists());
        }
    }

    #[test]
    fn a_name_is_never_replaced_where_the_system_cannot_refuse_it() {
        let (_dir, root) = folder();
        let at = |name: &str| root.join(name);
        fs::write(at("file"), "file").unwrap();
        fs::create_dir(at("folder")).unwrap();
        fs::write(at("folder/in"), "").unwrap();
        fs::write(at("taken"), "taken").unwrap();
        fs::create_dir(at("empty")).unwrap();
        for from in ["file", "folder"] {
            for to in ["taken", "empty"] {
                let error = reserve(&at(from), &at(to)).unwrap_err();
                assert!(error.to_string().ends_with("already exists"));
            }
        }
        assert_eq!(fs::read_to_string(at("taken")).unwrap(), "taken");
        reserve(&at("file"), &at("new")).unwrap();
        reserve(&at("folder"), &at("other")).unwrap();
        assert_eq!(fs::read_to_string(at("new")).unwrap(), "file");
        assert!(at("other/in").exists());
        // Without a file to move the name stays free.
        assert!(reserve(&at("gone"), &at("free")).is_err());
        assert!(!at("free").exists());
    }

    #[test]
    fn a_folder_without_write_permission_is_copied_with_it() {
        let (_dir, root) = folder();
        let mode = |path: &str| root.join(path).metadata().unwrap().mode() & 0o777;
        let set = |path: &str, mode| {
            fs::set_permissions(root.join(path), Permissions::from_mode(mode)).unwrap();
        };
        fs::create_dir_all(root.join("a/in")).unwrap();
        fs::write(root.join("a/in/file"), "").unwrap();
        for path in ["a/in/file", "a/in", "a"] {
            set(path, if path.ends_with("file") { 0o444 } else { 0o555 });
        }
        let op = Operation::Duplicate {
            from: root.join("a"),
            to: root.join("b"),
        };
        op.run(None, &Progress::default()).unwrap();
        assert_eq!(
            (mode("b"), mode("b/in"), mode("b/in/file")),
            (0o555, 0o555, 0o444)
        );
        for path in ["a", "a/in", "b", "b/in"] {
            set(path, 0o755);
        }
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    }

    #[test]
    fn a_copy_that_is_stopped_or_fails_leaves_nothing() {
        let (_dir, root) = folder();
        let from = root.join("a");
        fs::create_dir(&from).unwrap();
        // Takes no room, and more than one piece.
        let big = File::create(from.join("big")).unwrap();
        big.set_len(PIECE * 3).unwrap();
        let op = Operation::Duplicate {
            from: from.clone(),
            to: root.join("b"),
        };
        let progress = Progress::default();
        progress.stop();
        assert_eq!(op.run(None, &progress), Err(Failure::Stopped));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let progress = Progress::default();
        op.run(None, &progress).unwrap();
        assert_eq!(progress.copied(), PIECE * 3);
        let made = std::process::Command::new("mkfifo")
            .arg(from.join("pipe"))
            .status();
        assert!(made.unwrap().success());
        fs::remove_dir_all(root.join("b")).unwrap();
        assert!(text(op.run(None, &Progress::default())).contains("pipe is not"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn a_repository_inside_is_found() {
        let (_dir, root) = folder();
        fs::create_dir_all(root.join("a/b/c")).unwrap();
        assert_eq!(repository(&root), None);
        // A checkout of another repository has a file of that name.
        fs::write(root.join("a/b/.git"), "gitdir: x").unwrap();
        assert_eq!(repository(&root), Some(root.join("a/b")));
    }
}
