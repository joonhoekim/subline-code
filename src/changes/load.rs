//! Read what a diff tab covers: one changed file, or everything in a section
//! of a checkout. Runs away from the input thread and bounds what it reads.
use super::{
    Change, Key, Kind, Report, checkout, git,
    patch::{
        File, Hash, Patch,
        shape::{Shape, Unfolded},
    },
};
use crate::forge::requests::Address;
use crate::transcript::turns::Turn;
use std::{
    ffi::OsStr,
    fs,
    io::Read,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Component, Path, PathBuf},
    process::Stdio,
};

const BYTES: u64 = 16 * 1024 * 1024;
/// Lines of one diff.
pub const LINES: usize = 200_000;
/// New files of one section. Each is opened by itself.
const FILES: usize = 2000;
/// The error for a file or section that has none.
pub const MISSING: &str = "No remaining changes";

/// What one tab shows. Two tabs with equal targets are the same tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    File(Key),
    All(Scope),
    /// The edits of one turn of a conversation.
    Turn(Turn),
}

/// All files of a section in one checkout.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Scope {
    /// The checkout in a folder of several. Empty for the worktree itself.
    #[serde(with = "super::path")]
    pub dir: PathBuf,
    pub set: Set,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Set {
    Conflicts,
    /// Unstaged edits and new files, as the Changes section lists them.
    Changes,
    Untracked,
    Staged,
    /// The commits of this branch since it left its base.
    Branch,
    Commit(String),
    /// The files of a pull request, from the service that hosts it.
    Pull(Address),
}

impl Set {
    pub fn of(kind: Kind) -> Self {
        match kind {
            Kind::Conflicts => Self::Conflicts,
            Kind::Changes => Self::Changes,
            Kind::Staged => Self::Staged,
            Kind::Committed => Self::Branch,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Conflicts => "Conflicts".into(),
            Self::Changes => "All changes".into(),
            Self::Untracked => "Untracked".into(),
            Self::Staged => "All staged".into(),
            Self::Branch => "Branch".into(),
            Self::Commit(id) => format!("Commit {}", id.get(..9).unwrap_or(id)),
            Self::Pull(address) => format!("Files of {}", address.short()),
        }
    }

    /// Saved layouts are read back, and an ID becomes an argument of git.
    pub fn valid(&self) -> bool {
        match self {
            Self::Commit(id) => {
                (7..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
            }
            Self::Pull(address) => address.valid(),
            _ => true,
        }
    }

    fn has(&self, change: &Change) -> bool {
        match self {
            Self::Untracked => change.status == "??",
            Self::Commit(_) | Self::Pull(_) => false,
            set => *set == Self::of(change.key.kind),
        }
    }
}

#[derive(Debug)]
pub struct Loaded {
    pub patch: Patch,
    pub shape: Shape,
    /// The output it was read from. The next read can stop at the same one.
    pub raw: u64,
}

impl Target {
    /// Git cannot read it. The service has it.
    pub fn is_pull(&self) -> bool {
        matches!(self, Self::All(scope) if matches!(scope.set, Set::Pull(_)))
    }

    /// Another read finds the same.
    pub fn fixed(&self) -> bool {
        matches!(self, Self::All(scope) if matches!(scope.set, Set::Commit(_)))
    }
}

impl Report {
    /// The changes of a scope, in the order of the list.
    pub fn within<'a>(&'a self, scope: &'a Scope) -> impl Iterator<Item = &'a Change> {
        let group = self.groups.iter().find(|g| g.dir == scope.dir);
        let range = match group {
            Some(group) => group.range.clone(),
            None if self.groups.is_empty() => 0..self.items.len(),
            None => 0..0,
        };
        self.items[range].iter().filter(|c| scope.set.has(c))
    }

    /// The directory and the checkout of a path or scope.
    fn place(&self, root: &Path, path: &Path, exact: bool) -> Result<(PathBuf, PathBuf), String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if self.groups.is_empty() {
            return Ok((root.to_owned(), PathBuf::new()));
        }
        let group = self
            .groups
            .iter()
            .find(|g| path == g.dir || !exact && path.starts_with(&g.dir))
            .ok_or(MISSING)?;
        if let Some(error) = &group.error {
            return Err(error.clone());
        }
        if Some(checkout(root, &group.dir)?) != group.checkout {
            return Err("Git checkout changed".into());
        }
        Ok((root.join(&group.dir), group.dir.clone()))
    }

    /// None when the output is still `old`.
    pub fn load(
        &self,
        root: &Path,
        target: &Target,
        shape: &Shape,
        old: Option<u64>,
    ) -> Result<Option<Loaded>, String> {
        let mut read = Reading::default();
        let dir = match target {
            Target::Turn(turn) => {
                let raw = turn.stamp();
                if raw.is_some() && raw == old {
                    return Ok(None);
                }
                let patch = turn.patch(root, LINES, shape.hide_space)?;
                let raw = raw.unwrap_or_default();
                let shape = shape.clone();
                return Ok(Some(Loaded { patch, shape, raw }));
            }
            Target::File(key) => {
                let (base, dir) = self.place(root, &key.path, false)?;
                let change = self.items.iter().find(|c| c.key == *key).ok_or(MISSING)?;
                let path = key.path.strip_prefix(&dir).map_err(|_| MISSING)?;
                read.file(&base, &dir, path, change)?;
                dir
            }
            Target::All(scope) => {
                let (base, dir) = self.place(root, &scope.dir, true)?;
                self.section(&base, scope, &mut read)?;
                dir
            }
        };
        read.finish(&dir, shape, old)
    }

    fn section(&self, base: &Path, scope: &Scope, read: &mut Reading) -> Result<(), String> {
        let first = self.within(scope).next();
        const ALL: [&str; 3] = ["--find-renames", "--", "."];
        match &scope.set {
            Set::Commit(id) if scope.set.valid() => read.git(
                base,
                "show",
                &["--format=", "--first-parent", "-m", id],
                &ALL,
            )?,
            Set::Commit(_) => return Err("Expected a commit ID".into()),
            _ if first.is_none() => {}
            Set::Conflicts => read.git(base, "diff", &["--diff-filter=U"], &ALL)?,
            Set::Changes => {
                read.git(base, "diff", &["--diff-filter=u"], &ALL)?;
                // Git also compares a conflicted file with the version of
                // this branch. It belongs to the conflicts only.
                let conflicts = Scope {
                    set: Set::Conflicts,
                    ..scope.clone()
                };
                let paths: Vec<_> = self
                    .within(&conflicts)
                    .filter_map(|c| c.key.path.strip_prefix(&scope.dir).ok())
                    .collect();
                read.patch.files.retain(|f| !paths.contains(&&*f.path));
            }
            Set::Staged => read.git(base, "diff", &["--cached", "--diff-filter=u"], &ALL)?,
            Set::Branch => {
                let range = first.and_then(|c| c.comparison.as_ref());
                let range = range.ok_or("Comparison unavailable")?;
                read.git(base, "diff", &[&range.base, &range.head], &ALL)?;
            }
            Set::Untracked | Set::Pull(_) => {}
        }
        if matches!(scope.set, Set::Changes | Set::Untracked) {
            let new = self.within(scope).filter(|c| c.status == "??");
            for (n, change) in new.enumerate() {
                if n >= FILES || read.full() {
                    read.patch.truncated = true;
                    break;
                }
                let path = &change.key.path;
                let path = path.strip_prefix(&scope.dir).map_err(|_| MISSING)?;
                // One that disappears meanwhile is gone with the next read.
                let _ = read.untracked(base, path);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Reading {
    patch: Patch,
    hash: Hash,
    bytes: u64,
    lines: usize,
    /// The checkout, command and revisions of the last output.
    source: Option<(PathBuf, String, Vec<String>)>,
}

/// More unchanged lines than a file has.
const WHOLE: &str = "--unified=10000000";

impl Reading {
    fn full(&self) -> bool {
        self.bytes >= BYTES || self.lines >= LINES
    }

    /// `dir` is the checkout, which `path` is relative to.
    fn file(
        &mut self,
        root: &Path,
        dir: &Path,
        path: &Path,
        change: &Change,
    ) -> Result<(), String> {
        inside(root, path)?;
        if change.status == "??" {
            return self.untracked(root, path);
        }
        // Git recognises a rename only when it sees both names.
        let from = change
            .from
            .as_deref()
            .and_then(|p| p.strip_prefix(dir).ok());
        let mut one = vec![OsStr::new("--find-renames"), "--".as_ref()];
        if from.is_none() {
            one[0] = OsStr::new("--no-renames");
        }
        one.push(path.as_os_str());
        one.extend(from.map(Path::as_os_str));
        let read = match change.key.kind {
            Kind::Committed => {
                let range = change.comparison.as_ref().ok_or("Comparison unavailable")?;
                self.git(root, "diff", &[&range.base, &range.head], &one)
            }
            Kind::Staged => self.git(root, "diff", &["--cached"], &one),
            Kind::Changes | Kind::Conflicts => self.git(root, "diff", &[], &one),
        };
        if from.is_some() {
            // The former name can be a folder by now, with files of its own.
            self.patch.files.retain(|f| f.path == path);
        }
        read
    }

    fn git(
        &mut self,
        root: &Path,
        command: &str,
        args: &[&str],
        paths: &[impl AsRef<OsStr>],
    ) -> Result<(), String> {
        let kept = args.iter().map(|a| a.to_string()).collect();
        self.source = Some((root.into(), command.into(), kept));
        let limit = BYTES - self.bytes.min(BYTES);
        let mut child = git(root)
            .args(["-c", "core.quotePath=true", "-c", "log.showRoot=true"])
            .args(["-c", "log.showSignature=false"])
            .arg(command)
            .args([
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--submodule=short",
                "--relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
            ])
            .args(args)
            .args(paths)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .unwrap()
            .take(limit + 1)
            .read_to_end(&mut bytes);
        let truncated = bytes.len() as u64 > limit;
        if truncated || read.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        read.map_err(|e| e.to_string())?;
        if !truncated && !status.success() {
            return Err(format!("git {command} failed ({status})"));
        }
        if truncated {
            // The line at the limit is not whole.
            let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            bytes.truncate(end);
        }
        self.hash.add(&bytes);
        self.bytes += bytes.len() as u64;
        let patch = Patch::parse(&bytes, LINES - self.lines.min(LINES));
        self.lines += patch.files.iter().map(|f| f.lines.len()).sum::<usize>();
        self.patch.files.extend(patch.files);
        self.patch.truncated |= truncated || patch.truncated;
        Ok(())
    }

    fn untracked(&mut self, root: &Path, path: &Path) -> Result<(), String> {
        inside(root, path)?;
        let limit = BYTES - self.bytes.min(BYTES);
        let (mut bytes, truncated) = content(&root.join(path), limit)?;
        let budget = LINES - self.lines.min(LINES);
        let lines = bytes.iter().enumerate().filter(|(_, b)| **b == b'\n');
        let cut = lines.map(|(i, _)| i + 1).nth(budget.saturating_sub(1));
        let cut = cut.filter(|&end| end < bytes.len());
        bytes.truncate(cut.unwrap_or(bytes.len()));
        self.patch.truncated |= truncated || cut.is_some();
        self.hash
            .add(path.as_os_str().as_encoded_bytes())
            .add(&[0])
            .add(&bytes);
        self.bytes += bytes.len() as u64;
        let file = File::untracked(path.into(), &bytes);
        self.lines += file.lines.len();
        self.patch.files.push(file);
        Ok(())
    }

    /// Read a file of the patch again with all its lines. The patch before
    /// decides what changed, so that one failure loses nothing.
    fn whole(&self, file: &File) -> Option<File> {
        let (root, command, args) = self.source.as_ref()?;
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        let mut read = Self {
            bytes: self.bytes,
            lines: self.lines,
            ..Self::default()
        };
        let mut paths = [WHOLE, "--find-renames", "--"].map(OsStr::new).to_vec();
        paths.push(file.path.as_os_str());
        paths.extend(file.from.as_deref().map(Path::as_os_str));
        read.git(root, command, &args, &paths).ok()?;
        let mut files = read.patch.files.into_iter();
        let found = files.find(|f| f.path == file.path && f.status == file.status);
        found.filter(|_| !read.patch.truncated)
    }

    fn finish(
        mut self,
        dir: &Path,
        shape: &Shape,
        old: Option<u64>,
    ) -> Result<Option<Loaded>, String> {
        let raw = self
            .hash
            .add(&[u8::from(self.patch.truncated), self.patch.files.len() as u8])
            .finish();
        if Some(raw) == old {
            return Ok(None);
        }
        for i in 0..self.patch.files.len() {
            let file = &self.patch.files[i];
            let wanted = shape.unfolded.get(&dir.join(&file.path));
            let wanted: Option<&Unfolded> = wanted.filter(|_| file.unfolds());
            let whole = wanted.and_then(|_| self.whole(file));
            if let Some(whole) = &whole {
                self.lines += whole.lines.len();
            }
            let file = &mut self.patch.files[i];
            file.too_large = wanted.is_some() && whole.is_none();
            file.shape(whole, wanted, shape.hide_space);
        }
        if !dir.as_os_str().is_empty() {
            for file in &mut self.patch.files {
                file.path = dir.join(&file.path);
                file.from = file.from.as_ref().map(|from| dir.join(from));
            }
        }
        Ok(Some(Loaded {
            patch: self.patch,
            shape: shape.clone(),
            raw,
        }))
    }
}

/// Refuse a path that leaves the checkout, itself or through a link.
pub fn inside(root: &Path, path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err("Expected a relative file path".into());
    }
    let mut parent = root.to_owned();
    for component in path.parent().unwrap().components() {
        parent.push(component);
        if parent.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            return Err("Expected a directory in the project".into());
        }
    }
    Ok(())
}

/// The start of a file, or the target of a link, and whether there is more.
pub fn content(path: &Path, limit: u64) -> Result<(Vec<u8>, bool), String> {
    let error = |e: std::io::Error| e.to_string();
    let kind = path.symlink_metadata().map_err(error)?.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(path).map_err(error)?;
        return Ok((target.as_os_str().as_bytes().to_vec(), false));
    }
    if !kind.is_file() {
        return Err("Expected a file in the project".into());
    }
    let file = fs::File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(error)?;
    let mut bytes = vec![];
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    let more = bytes.len() as u64 > limit;
    bytes.truncate(limit as usize);
    Ok((bytes, more))
}

pub struct Commit {
    pub id: String,
    pub subject: String,
}

/// Recent commits, the newest first.
pub fn commits(root: &Path, count: usize) -> Result<Vec<Commit>, String> {
    let bytes = super::output(
        root,
        &[
            "log",
            "-z",
            "--no-show-signature",
            "--no-color",
            &format!("--max-count={count}"),
            "--format=%H %h  %s  ·  %an, %cr",
        ],
    )?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .split('\0')
        .filter_map(|line| line.split_once(' '))
        .map(|(id, subject)| Commit {
            id: id.into(),
            subject: crate::sessions::clean(subject),
        })
        .collect())
}

#[cfg(test)]
#[path = "load/tests.rs"]
mod tests;
