//! Copy files that Git ignores, such as `.env`, from the main checkout into a
//! new worktree. Git decides what matches a pattern and what is ignored. The
//! copy never leaves either checkout, follows no link and replaces nothing.
use crate::create;
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File, Permissions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

/// More files than this ask first, whatever their size.
const MANY: usize = 50_000;
/// Listing stops here. Nobody waits for such a copy.
const MOST: usize = 2_000_000;

/// What the copy has done so far, for whoever watches it.
#[derive(Default)]
pub struct Progress {
    files: AtomicU64,
    bytes: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    /// None before the first file.
    pub fn text(&self, plan: &Plan) -> Option<String> {
        let (files, bytes) = (self.files.load(Relaxed), self.bytes.load(Relaxed));
        (files > 0 || bytes > 0).then(|| {
            format!(
                "Copying {files} of {} files · {} of {}",
                plan.files.len(),
                size(bytes),
                size(plan.bytes)
            )
        })
    }
}

#[derive(Clone, Default)]
pub struct Plan {
    from: PathBuf,
    /// Relative to the main checkout.
    files: Vec<PathBuf>,
    pub bytes: u64,
    /// What a pattern names but the copy leaves out, with the reason.
    pub skipped: Vec<String>,
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes >> 10),
        1_048_576..1_073_741_824 => format!("{} MB", bytes >> 20),
        _ => format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64),
    }
}

/// Files left out of a copy that are named one by one.
pub(crate) const MOST_NOTES: usize = 20;

/// What a report says about the files a copy left out. A package folder can
/// have thousands of links.
pub fn notes(left: Vec<String>) -> Vec<String> {
    let hidden = left.len().saturating_sub(MOST_NOTES);
    let shown = left.into_iter().take(MOST_NOTES);
    let mut notes: Vec<_> = shown.map(|n| format!("Not copied: {n}")).collect();
    if hidden > 0 {
        notes.push(format!("Not copied: {hidden} more"));
    }
    notes
}

impl Plan {
    pub fn from(&self) -> &Path {
        &self.from
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// `1 ignored file, 12 B`
    pub fn summary(&self) -> String {
        let count = self.files.len();
        let s = if count == 1 { "" } else { "s" };
        format!("{count} ignored file{s}, {}", size(self.bytes))
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The question to ask before a copy this large. None when it is small.
    pub fn question(&self, limit: u64) -> Option<String> {
        (self.bytes > limit || self.files.len() > MANY)
            .then(|| format!("Copy {} in {} files?", size(self.bytes), self.files.len()))
    }
}

fn failed(path: &Path, e: io::Error) -> String {
    format!("Cannot copy {} · {e}", path.display())
}

/// List what matches. Nothing is copied yet.
pub fn plan(from: &Path, patterns: &[String]) -> Result<Plan, String> {
    let mut plan = Plan {
        from: from.to_owned(),
        ..Plan::default()
    };
    if patterns.is_empty() {
        return Ok(plan);
    }
    let temp = |e: io::Error| format!("Cannot list files to copy · {e}");
    let mut rules = tempfile::NamedTempFile::new().map_err(temp)?;
    for pattern in patterns {
        writeln!(rules, "{pattern}").map_err(temp)?;
    }
    let mut exclude = std::ffi::OsString::from("--exclude-from=");
    exclude.push(rules.path());
    // A file on disk between the two commands, since both can be long.
    let mut matching = tempfile::tempfile().map_err(temp)?;
    let mut listed = create::git(from)
        .args(["ls-files", "-z", "--others", "--ignored"])
        .arg(exclude)
        .stdout(matching.try_clone().map_err(temp)?)
        .stderr(Stdio::null())
        .spawn()
        .map_err(temp)?;
    if !listed.wait().map_err(temp)?.success() {
        return Err("Git could not list the files to copy".into());
    }
    io::Seek::rewind(&mut matching).map_err(temp)?;
    // Untracked files that Git does not ignore are work in progress there.
    let ignored = create::git(from)
        .args(["check-ignore", "-z", "--stdin"])
        .stdin(matching)
        .stderr(Stdio::null())
        .output()
        .map_err(temp)?;
    if !matches!(ignored.status.code(), Some(0 | 1)) {
        return Err("Git could not check the files to copy".into());
    }
    for name in ignored.stdout.split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let path = PathBuf::from(OsStr::from_bytes(name));
        let mut skip = |reason: &str| {
            plan.skipped.push(format!("{} · {reason}", path.display()));
        };
        if name.ends_with(b"/") {
            skip("another repository");
            continue;
        }
        let full = from.join(&path);
        let Ok(meta) = full.symlink_metadata() else {
            continue;
        };
        if meta.is_symlink() {
            if !stays_inside(&path, &fs::read_link(&full).map_err(|e| failed(&full, e))?) {
                skip("a link that leaves the repository");
                continue;
            }
        } else if !meta.is_file() {
            skip("not a regular file");
            continue;
        }
        plan.bytes += if meta.is_file() { meta.len() } else { 0 };
        plan.files.push(path);
        if plan.files.len() > MOST {
            return Err(format!("More than {MOST} files match the copy patterns"));
        }
    }
    Ok(plan)
}

/// Whether a link at `path`, relative to the root, points below the root.
fn stays_inside(path: &Path, target: &Path) -> bool {
    let mut depth = path.components().count() - 1;
    for part in target.components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    true
}

/// Folders on the way to a file, each checked once. The branch may have a link
/// where the main checkout has a folder.
struct Folders<'a> {
    from: &'a Path,
    to: &'a Path,
    seen: HashMap<PathBuf, bool>,
    /// Folders made here and the mode they get once they are full.
    made: Vec<(PathBuf, u32)>,
}

impl Folders<'_> {
    fn ready(&mut self, dir: &Path) -> io::Result<bool> {
        if dir.as_os_str().is_empty() {
            return Ok(true);
        }
        if let Some(&ready) = self.seen.get(dir) {
            return Ok(ready);
        }
        let mut ready = self.ready(dir.parent().unwrap_or(Path::new("")))?;
        if ready {
            let source = self.from.join(dir).symlink_metadata()?;
            let target = self.to.join(dir);
            ready = source.is_dir();
            match target.symlink_metadata() {
                Ok(meta) => ready &= meta.is_dir(),
                Err(e) if e.kind() == io::ErrorKind::NotFound && ready => {
                    // Private until it is full, like the files in it.
                    fs::DirBuilder::new().mode(0o700).create(&target)?;
                    self.made
                        .push((target, source.permissions().mode() & 0o777));
                }
                Err(e) => return Err(e),
            }
        }
        self.seen.insert(dir.to_owned(), ready);
        Ok(ready)
    }
}

/// Copy the plan into a new worktree. Returns notes about files left out. An
/// error leaves what was copied so far.
pub fn copy(plan: &Plan, to: &Path, progress: &Arc<Progress>) -> Result<Vec<String>, String> {
    let mut notes = plan.skipped.clone();
    let mut folders = Folders {
        from: &plan.from,
        to,
        seen: HashMap::new(),
        made: vec![],
    };
    for path in &plan.files {
        if progress.cancel.load(Relaxed) {
            break;
        }
        let parent = path.parent().unwrap_or(Path::new(""));
        if !folders.ready(parent).map_err(|e| failed(path, e))? {
            notes.push(format!(
                "{} · its folder is a link or a file",
                path.display()
            ));
            continue;
        }
        match file(&plan.from.join(path), &to.join(path), progress) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                notes.push(format!("{} · already in the branch", path.display()));
            }
            Err(_) if progress.cancel.load(Relaxed) => continue,
            // It went away since it was listed.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed(path, e)),
        }
        progress.files.fetch_add(1, Relaxed);
    }
    for (dir, mode) in folders.made.iter().rev() {
        fs::set_permissions(dir, Permissions::from_mode(*mode)).map_err(|e| failed(dir, e))?;
    }
    if progress.cancel.load(Relaxed) {
        return Err("Copying stopped. The worktree has part of the files.".into());
    }
    Ok(notes)
}

fn file(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    let mut source = match File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(from)
    {
        Err(e) if e.raw_os_error() == Some(nix::libc::ELOOP) => {
            return std::os::unix::fs::symlink(fs::read_link(from)?, to);
        }
        result => result?,
    };
    let meta = source.metadata()?;
    if !meta.is_file() {
        return Ok(());
    }
    let (mut target, filled) = clone(&source, to)?;
    if filled {
        progress.bytes.fetch_add(meta.len(), Relaxed);
    }
    // In pieces, so that one large file still shows progress and can stop.
    let mut left = !filled;
    while left {
        if progress.cancel.load(Relaxed) {
            fs::remove_file(to)?;
            return Err(io::Error::other("stopped"));
        }
        let n = io::copy(&mut (&mut source).take(64 << 20), &mut target)?;
        progress.bytes.fetch_add(n, Relaxed);
        left = n > 0;
    }
    target.set_permissions(Permissions::from_mode(meta.permissions().mode() & 0o777))
}

/// Private until it is complete, since it may hold secrets.
fn new(path: &Path) -> io::Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Make the target, sharing the blocks of the source where the file system
/// can. False means that the contents are still to be copied.
#[cfg(not(target_os = "macos"))]
fn clone(_source: &File, to: &Path) -> io::Result<(File, bool)> {
    let target = new(to)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let (from, to) = (_source.as_raw_fd(), target.as_raw_fd());
        // SAFETY: both descriptors are open files for the length of the call.
        let result = unsafe { nix::libc::ioctl(to, nix::libc::FICLONE, from) };
        if result == 0 {
            return Ok((target, true));
        }
    }
    Ok((target, false))
}

#[cfg(target_os = "macos")]
fn clone(source: &File, to: &Path) -> io::Result<(File, bool)> {
    use std::os::fd::AsRawFd;
    let path = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: the descriptor is open and the path ends with a zero byte.
    let result = unsafe {
        nix::libc::fclonefileat(source.as_raw_fd(), nix::libc::AT_FDCWD, path.as_ptr(), 0)
    };
    if result == 0 {
        return Ok((File::open(to)?, true));
    }
    new(to).map(|target| (target, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git;
    use std::os::unix::fs::symlink;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let repo = base.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        fs::write(repo.join(".gitignore"), "*.secret\ncache/\nconf/\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--no-gpg-sign", "-m", "initial"]);
        let target = base.join("target");
        fs::create_dir(&target).unwrap();
        (temp, repo, target)
    }

    fn run(from: &Path, patterns: &[&str], to: &Path) -> Vec<String> {
        let patterns: Vec<_> = patterns.iter().map(|s| s.to_string()).collect();
        copy(&plan(from, &patterns).unwrap(), to, &Arc::default()).unwrap()
    }

    #[test]
    fn copies_only_ignored_matches_with_their_modes_and_contents() {
        let (_temp, repo, target) = fixture();
        let odd = Path::new(OsStr::from_bytes(b"cache/\xff \n.bin"));
        fs::create_dir_all(repo.join("cache/deep")).unwrap();
        fs::write(repo.join(odd), [0u8; 3000]).unwrap();
        fs::write(repo.join("cache/deep/tool"), "x").unwrap();
        fs::write(repo.join("a.secret"), "key").unwrap();
        fs::write(repo.join("b.secret"), "other").unwrap();
        fs::write(repo.join("draft"), "untracked, not ignored").unwrap();
        let mode = |path: &str, mode| {
            fs::set_permissions(repo.join(path), Permissions::from_mode(mode)).unwrap();
        };
        mode("a.secret", 0o600);
        mode("cache/deep/tool", 0o755);
        mode("cache/deep", 0o500);
        let notes = run(
            &repo,
            &["/a.secret", "cache/", "draft", ".gitignore"],
            &target,
        );
        mode("cache/deep", 0o700);
        assert_eq!(notes, [""; 0]);
        let at = |path: &str| target.join(path).metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(at("a.secret"), 0o600);
        assert_eq!((at("cache/deep/tool"), at("cache/deep")), (0o755, 0o500));
        assert_eq!(fs::read(target.join(odd)).unwrap(), [0u8; 3000]);
        for absent in ["b.secret", "draft", ".gitignore"] {
            assert!(!target.join(absent).exists(), "{absent}");
        }
        fs::set_permissions(target.join("cache/deep"), Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_new_folder_is_private_until_it_is_full() {
        let (_temp, repo, target) = fixture();
        fs::create_dir(repo.join("conf")).unwrap();
        let mut folders = Folders {
            from: &repo,
            to: &target,
            seen: HashMap::new(),
            made: vec![],
        };
        assert!(folders.ready(Path::new("conf")).unwrap());
        let mode = target.join("conf").metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn stays_in_both_checkouts_and_replaces_nothing() {
        let (temp, repo, target) = fixture();
        let outside = temp.path().canonicalize().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::create_dir_all(repo.join("conf/sub")).unwrap();
        fs::write(repo.join("conf/one"), "new").unwrap();
        fs::write(repo.join("conf/sub/two"), "new").unwrap();
        fs::write(repo.join("kept.secret"), "new").unwrap();
        symlink("one", repo.join("conf/inside")).unwrap();
        symlink("../../outside", repo.join("conf/out")).unwrap();
        symlink(&outside, repo.join("conf/abs")).unwrap();
        git(&repo, &["init", "-q", "conf/nested"]);
        fs::write(repo.join("conf/nested/file"), "x").unwrap();
        // The branch has a link where the main checkout has a folder.
        fs::create_dir(target.join("conf")).unwrap();
        symlink(&outside, target.join("conf/sub")).unwrap();
        fs::write(target.join("kept.secret"), "old").unwrap();
        let notes = run(&repo, &["conf/", "*.secret"], &target).join("\n");
        for part in [
            "conf/nested/ · another repository",
            "conf/out · a link that leaves",
            "conf/abs · a link that leaves",
            "conf/sub/two · its folder is a link",
            "kept.secret · already in the branch",
        ] {
            assert!(notes.contains(part), "{part}: {notes}");
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert_eq!(fs::read(target.join("kept.secret")).unwrap(), b"old");
        assert_eq!(fs::read(target.join("conf/one")).unwrap(), b"new");
        assert_eq!(
            fs::read_link(target.join("conf/inside")).unwrap(),
            Path::new("one")
        );
        assert!(!target.join("conf/out").is_symlink());
    }

    #[test]
    fn a_large_copy_asks_and_a_stopped_one_says_so() {
        let (_temp, repo, target) = fixture();
        fs::write(repo.join("a.secret"), vec![1; 5000]).unwrap();
        let plan = plan(&repo, &["*.secret".into()]).unwrap();
        assert_eq!(plan.question(5000), None);
        assert_eq!(plan.question(4999).unwrap(), "Copy 4 KB in 1 files?");
        let progress = Arc::new(Progress::default());
        progress.cancel.store(true, Relaxed);
        assert!(
            copy(&plan, &target, &progress)
                .unwrap_err()
                .contains("stopped")
        );
        progress.cancel.store(false, Relaxed);
        copy(&plan, &target, &progress).unwrap();
        assert_eq!(
            progress.text(&plan).unwrap(),
            "Copying 1 of 1 files · 4 KB of 4 KB"
        );
    }
}
