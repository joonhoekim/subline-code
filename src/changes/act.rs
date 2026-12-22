//! Stage, unstage and discard single paths. The list on screen can be older
//! than the repository, so each step reads the state again and leaves out
//! what no longer applies. Plumbing commands take the paths literally, one by
//! one: a pathspec for a file would also match a folder of that name.
use super::{
    Key, Kind,
    repo::{self, Failure, Repo},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verb {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub verb: Verb,
    pub parts: Vec<(Repo, Vec<Key>)>,
    /// The user answered the question this request led to.
    pub sure: bool,
    /// When the user was asked to discard without the trash. A file that
    /// changed after that stays, because its contents would be lost unseen.
    pub permanent: Option<SystemTime>,
}

#[derive(Debug, PartialEq)]
pub enum Problem {
    Busy(String),
    /// Conflicted files that still have markers. Nothing was staged.
    Markers(Vec<PathBuf>),
    /// Unstaging takes the other branch's changes out of a merge.
    Merging,
    /// These files could not go to the trash and are untouched.
    Trash {
        reason: String,
        left: Request,
    },
    Other(String),
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Busy(text) => Self::Busy(text),
            Failure::Other(text) => Self::Other(text),
        }
    }
}

impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self::Other(text)
    }
}

/// A program that moves files to the system trash.
#[derive(Clone, Debug, PartialEq)]
pub struct Trash {
    pub program: PathBuf,
    pub args: Vec<&'static str>,
}

impl Trash {
    pub fn find() -> Option<Self> {
        let path = std::env::var_os("PATH")?;
        let tools: [(&str, &[&str]); 3] = [("gio", &["trash"]), ("trash-put", &[]), ("trash", &[])];
        tools.into_iter().find_map(|(name, args)| {
            let mut dirs = std::env::split_paths(&path).filter(|d| d.is_absolute());
            let program = dirs.find_map(|dir| Some(dir.join(name)).filter(|p| p.is_file()))?;
            Some(Self {
                program,
                args: args.to_vec(),
            })
        })
    }

    /// Returns why the last one stayed, if any did. Look at the files to
    /// learn which.
    pub fn put(&self, files: &[PathBuf]) -> Result<(), String> {
        let mut command = Command::new(&self.program);
        command.args(&self.args).args(files);
        let out = repo::detached(&mut command)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        let out = out.map_err(|e| format!("{} · {e}", self.program.display()))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(repo::message(&out.stderr))
        }
    }
}

struct Entry {
    index: u8,
    worktree: u8,
    /// The commit, modified and untracked marks of a submodule.
    submodule: Option<[u8; 3]>,
    intent: bool,
}

const UNTRACKED: u8 = b'?';
const CONFLICT: u8 = b'U';

fn entries(root: &Path, prefix: &[u8], keys: &[Key]) -> Result<HashMap<PathBuf, Entry>, String> {
    let mut args = vec![
        "status".into(),
        "--porcelain=v2".into(),
        "-z".into(),
        "-uall".into(),
        "--no-renames".into(),
        "--ignore-submodules=none".into(),
        "--".into(),
    ];
    // Naming a few paths spares Git the search for all others.
    if keys.len() <= 64 {
        args.extend(keys.iter().map(|k| {
            let mut spec = std::ffi::OsString::from(":(literal)");
            spec.push(&k.path);
            spec
        }));
    } else {
        args.push(".".into());
    }
    let mut command = repo::command(root);
    command.args(["--no-optional-locks", "-c", "core.fsmonitor=false"]);
    let out = command.args(args).output();
    let out = out.map_err(|e| format!("Could not run git: {e}"))?;
    if !out.status.success() {
        return Err(repo::message(&out.stderr));
    }
    let mut found = HashMap::new();
    for record in out.stdout.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        // "1 XY sub mH mI mW hH hI path", "u XY sub m1 m2 m3 mW h1 h2 h3 path"
        // and "? path".
        let count = match record[0] {
            b'1' => 9,
            b'u' => 11,
            b'?' => 2,
            _ => return Err("Invalid git status record".into()),
        };
        let fields: Vec<_> = record.splitn(count, |&b| b == b' ').collect();
        let path = fields.last().filter(|_| fields.len() == count);
        let path = path.and_then(|p| p.strip_prefix(prefix));
        let path = path.ok_or("Path outside project")?;
        let entry = if count == 2 {
            Entry {
                index: UNTRACKED,
                worktree: UNTRACKED,
                submodule: None,
                intent: false,
            }
        } else {
            let (&[x, y], &[s, a, b, c]) = (fields[1], fields[2]) else {
                return Err("Invalid git status record".into());
            };
            Entry {
                index: if count == 11 { CONFLICT } else { x },
                worktree: y,
                submodule: (s == b'S').then_some([a, b, c]),
                intent: count == 9 && x == b'.' && y == b'A',
            }
        };
        found.insert(OsStr::from_bytes(path).into(), entry);
    }
    Ok(found)
}

/// Whether a file has lines that begin or end a conflict. Reads in pieces, so
/// that a large file or a very long line needs no memory.
fn has_markers(path: &Path) -> bool {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buffer = vec![0; 64 * 1024];
    // The marker so far, while only its character was seen on the line.
    let (mut mark, mut length, mut start) = (0, 0, true);
    while let Ok(n @ 1..) = file.read(&mut buffer) {
        for &byte in &buffer[..n] {
            if start && matches!(byte, b'<' | b'>') {
                (mark, length) = (byte, 1);
            } else if length > 0 && byte == mark {
                length += 1;
                if length == 7 {
                    return true;
                }
            } else {
                length = 0;
            }
            start = byte == b'\n';
        }
    }
    false
}

/// Whether the folders above a path are real folders inside the checkout.
/// Writing below a link or replacing a file with a folder would touch
/// something the user did not name.
fn reachable(root: &Path, path: &Path) -> bool {
    let mut above = root.to_owned();
    let Some(parent) = path.parent() else {
        return false;
    };
    for part in parent.components() {
        above.push(part);
        match above.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == ErrorKind::NotFound => return true,
            _ => return false,
        }
    }
    true
}

/// The change time also moves when a program restores an old modified time.
pub fn changed_since(path: &Path, asked: SystemTime) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        let time = Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec() as u32);
        SystemTime::UNIX_EPOCH + time > asked
    })
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn list(paths: &[&Path]) -> Vec<u8> {
    let mut bytes = vec![];
    for path in paths {
        bytes.extend(path.as_os_str().as_bytes());
        bytes.push(0);
    }
    bytes
}

impl Request {
    pub fn new(verb: Verb, parts: Vec<(Repo, Vec<Key>)>) -> Self {
        Self {
            verb,
            parts,
            sure: false,
            permanent: None,
        }
    }

    pub fn count(&self) -> usize {
        self.parts.iter().map(|(_, keys)| keys.len()).sum()
    }

    /// Returns what was left out on purpose. Running a request again after a
    /// problem continues with what is still to do.
    pub fn run(&self, trash: Option<&Trash>) -> Result<Vec<String>, Problem> {
        let mut notes = vec![];
        let mut stuck: Option<(String, Vec<_>)> = None;
        if self.verb == Verb::Stage && !self.sure {
            // Ask before any checkout changes.
            let mut marked = vec![];
            for (repo, keys) in &self.parts {
                let conflicts = keys.iter().filter(|k| k.kind == Kind::Conflicts);
                let files = conflicts.filter(|k| has_markers(&repo.root().join(&k.path)));
                marked.extend(files.map(|k| repo.dir.join(&k.path)));
            }
            if !marked.is_empty() {
                return Err(Problem::Markers(marked));
            }
        }
        for (repo, keys) in &self.parts {
            repo.verify()?;
            if keys.iter().any(|k| !safe(&k.path)) {
                return Err(Problem::Other("Expected a relative file path".into()));
            }
            let root = repo.root();
            let out = repo::read(&root, &["rev-parse", "--show-prefix"])?;
            let prefix = out.strip_suffix(b"\n").unwrap_or(&out);
            match self.verb {
                Verb::Stage => stage(&root, prefix, keys, &mut notes)?,
                Verb::Unstage => {
                    if !self.sure && exists(&repo::git_path(&root, "MERGE_HEAD")?) {
                        return Err(Problem::Merging);
                    }
                    unstage(&root, prefix, keys)?;
                }
                Verb::Discard => {
                    let trash = trash.filter(|_| self.permanent.is_none());
                    if let Some((reason, left)) =
                        discard(&root, prefix, keys, trash, self.permanent, &mut notes)?
                    {
                        let all = stuck.get_or_insert((reason, vec![]));
                        all.1.push((repo.clone(), left));
                    }
                }
            }
        }
        match stuck {
            Some((reason, parts)) => Err(Problem::Trash {
                reason,
                left: Self::new(Verb::Discard, parts),
            }),
            None => Ok(notes),
        }
    }
}

fn safe(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn own_repository(path: &Path) -> bool {
    path.as_os_str().as_bytes().ends_with(b"/")
}

fn stage(root: &Path, prefix: &[u8], keys: &[Key], notes: &mut Vec<String>) -> Result<(), Failure> {
    let found = entries(root, prefix, keys)?;
    let (mut paths, mut hidden) = (vec![], vec![]);
    for key in keys {
        let path = key.path.as_path();
        let Some((path, entry)) = found.get_key_value(path) else {
            continue;
        };
        let name = path.to_string_lossy();
        if entry.index == UNTRACKED && own_repository(path) {
            notes.push(format!("{name} is a repository of its own"));
        } else if entry.submodule.is_some_and(|[commit, ..]| commit == b'.')
            && entry.worktree == b'M'
        {
            notes.push(format!("Commit the changes inside {name} first"));
        } else if entry.index == CONFLICT && key.kind != Kind::Conflicts {
            // Staging would resolve it without looking for markers.
            notes.push(format!("{name} is in conflict now"));
        } else if entry.worktree == b'D' && !reachable(root, path) {
            hidden.push(path.as_path());
        } else if entry.worktree != b'.' {
            paths.push(path.as_path());
        }
    }
    if !hidden.is_empty() {
        // Git refuses to look below a link that took the place of a folder.
        let args = ["update-index", "--force-remove", "-z", "--stdin"];
        repo::update(root, &args, &list(&hidden))?;
    }
    if paths.is_empty() {
        return Ok(());
    }
    let args = [
        "update-index",
        "--add",
        "--remove",
        "--replace",
        "-z",
        "--stdin",
    ];
    repo::update(root, &args, &list(&paths))
}

/// A commit made meanwhile would turn the old versions into staged reversals,
/// so go back to the new HEAD then.
fn unstage(root: &Path, prefix: &[u8], keys: &[Key]) -> Result<(), Failure> {
    let mut head = repo::head_or_empty(root)?;
    for _ in 0..5 {
        unstage_to(root, prefix, keys, &head)?;
        let now = repo::head_or_empty(root)?;
        if now == head {
            break;
        }
        head = now;
    }
    Ok(())
}

fn unstage_to(root: &Path, prefix: &[u8], keys: &[Key], tree: &str) -> Result<(), Failure> {
    let wanted: HashSet<_> = keys.iter().map(|k| k.path.as_path()).collect();
    let args = [
        "diff-index",
        "--cached",
        "--raw",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
        tree,
        "--",
    ];
    let bytes = repo::read(root, &args)?;
    // ":oldmode newmode old new status" and the path from the top.
    let mut fields = bytes.split(|&b| b == 0);
    let mut lines = vec![];
    while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
        let own = path.strip_prefix(prefix);
        if !own.is_some_and(|p| wanted.contains(Path::new(OsStr::from_bytes(p)))) {
            continue;
        }
        let parts: Vec<_> = change.split(|&b| b == b' ').collect();
        let [mode, _, old, _, status] = parts[..] else {
            return Err(Failure::Other("Invalid git diff record".into()));
        };
        if status == b"U" {
            continue;
        }
        // Mode zero removes the entry.
        lines.extend(mode.strip_prefix(b":").unwrap_or(mode));
        lines.push(b' ');
        lines.extend(old);
        lines.push(b'\t');
        lines.extend(path);
        lines.push(0);
    }
    if lines.is_empty() {
        return Ok(());
    }
    repo::update(root, &["update-index", "-z", "--index-info"], &lines)
}

/// With a trash, everything that would be lost goes there first. Returns the
/// files it did not take, which stay as they are.
fn discard(
    root: &Path,
    prefix: &[u8],
    keys: &[Key],
    trash: Option<&Trash>,
    permanent: Option<SystemTime>,
    notes: &mut Vec<String>,
) -> Result<Option<(String, Vec<Key>)>, Problem> {
    let found = entries(root, prefix, keys)?;
    let (mut remove, mut restore, mut intents) = (vec![], vec![], vec![]);
    for key in keys.iter().filter(|k| k.kind == Kind::Changes) {
        let Some((path, entry)) = found.get_key_value(&key.path) else {
            continue;
        };
        let name = path.to_string_lossy();
        if entry.index == UNTRACKED && own_repository(path) {
            notes.push(format!("{name} is a repository of its own"));
        } else if entry.submodule.is_some() {
            notes.push(format!("{name} is a submodule. Discard inside it"));
        } else if entry.index == CONFLICT || entry.worktree == b'.' {
            notes.push(format!("{name} changed meanwhile"));
        } else if permanent.is_some_and(|asked| changed_since(&root.join(path), asked)) {
            notes.push(format!("{name} changed after the question, so it stays"));
        } else if !reachable(root, path)
            || root.join(path).symlink_metadata().is_ok_and(|m| m.is_dir())
        {
            notes.push(format!("Something else is in the place of {name}"));
        } else if entry.index == UNTRACKED || entry.intent {
            remove.push(path.as_path());
            if entry.intent {
                intents.push(path.as_path());
            }
        } else {
            restore.push(path.as_path());
        }
    }
    let gone: Vec<_> = remove.iter().chain(&restore).copied().collect();
    let gone: Vec<_> = gone.into_iter().filter(|p| exists(&root.join(p))).collect();
    let mut left = HashSet::new();
    let mut reason = String::new();
    if let Some(trash) = trash {
        let tracked: HashSet<_> = restore.iter().copied().collect();
        // The previous contents are put away and brought back in small steps,
        // so that few files are missing at any time.
        for part in gone.chunks(100) {
            let files: Vec<_> = part.iter().map(|p| root.join(p)).collect();
            let result = trash.put(&files);
            let stayed = part.iter().filter(|p| exists(&root.join(p)));
            left.extend(stayed.copied());
            if let Err(error) = result {
                reason = error;
            }
            let back: Vec<_> = part
                .iter()
                .copied()
                .filter(|p| tracked.contains(p) && !left.contains(p))
                .collect();
            check_out(root, &back, false).map_err(|e| {
                Problem::Other(format!("{e}. The previous contents are in the trash"))
            })?;
        }
        let present: HashSet<_> = gone.iter().copied().collect();
        let missing: Vec<_> = tracked.difference(&present).copied().collect();
        check_out(root, &missing, false)?;
    } else if permanent.is_some() {
        for path in &remove {
            match fs::remove_file(root.join(path)) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    return Err(Problem::Other(format!("{} · {e}", path.to_string_lossy())));
                }
                _ => {}
            }
        }
        check_out(root, &restore, true)?;
    } else {
        reason = "No program for the trash found".into();
        left.extend(gone);
    }
    remove.retain(|p| !left.contains(p));
    intents.retain(|p| !left.contains(p));
    // Git shows no empty folders, so they would stay unnoticed.
    for path in &remove {
        let mut above = path.parent();
        while let Some(dir) = above.filter(|d| !d.as_os_str().is_empty()) {
            if fs::remove_dir(root.join(dir)).is_err() {
                break;
            }
            above = dir.parent();
        }
    }
    if !intents.is_empty() {
        let args = ["update-index", "--force-remove", "-z", "--stdin"];
        repo::update(root, &args, &list(&intents))?;
    }
    if left.is_empty() {
        return Ok(None);
    }
    let left = left.into_iter().map(|path| Key {
        path: path.to_owned(),
        kind: Kind::Changes,
    });
    Ok(Some((reason, left.collect())))
}

/// Write the index's version. This needs no lock on the index. Without
/// `replace`, a file another program wrote there meanwhile stays.
fn check_out(root: &Path, paths: &[&Path], replace: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["checkout-index", "-z", "--stdin"];
    if replace {
        args.push("--force");
    }
    repo::update(root, &args, &list(paths)).map_err(|e| match e {
        Failure::Busy(text) | Failure::Other(text) => text,
    })
}

#[cfg(test)]
mod tests;
