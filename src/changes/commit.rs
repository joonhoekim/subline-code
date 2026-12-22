//! Record what is staged. Hooks can run for minutes while an agent goes on
//! staging in the same checkout, and Git reads the index again after them. A
//! commit therefore works on a copy of the index from the moment the user
//! asked for it. What hooks add to the copy goes back into the index.
use super::{
    output::Output,
    repo::{self, Failure, Repo},
};
use std::{
    collections::{HashSet, hash_map::DefaultHasher},
    ffi::OsStr,
    fs::{self, File},
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Clean,
    Merge,
    CherryPick,
    Revert,
    /// Stopped to edit the commit that is already made.
    RebaseEdit,
    /// Stopped before the next commit is made.
    Rebase,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Staged {
    pub status: String,
    pub path: PathBuf,
    /// Tells two versions of one path apart.
    content: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Last {
    pub short: String,
    pub message: String,
    /// A remote branch that has this commit. Looked up only for an amend.
    pub published: Option<String>,
}

/// What a commit would record now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub head: Option<String>,
    /// None while HEAD is detached.
    pub branch: Option<String>,
    pub staged: Vec<Staged>,
    pub conflicts: usize,
    pub state: State,
    /// The message Git prepared for a merge, a pick or a squash.
    pub prepared: Option<String>,
    pub last: Option<Last>,
    /// The signature format when commits are signed.
    pub signs: Option<String>,
    /// Stands for HEAD, the branch and every staged version.
    pub print: u64,
}

fn git_dir(root: &Path) -> Result<PathBuf, String> {
    let out = repo::read(root, &["rev-parse", "--absolute-git-dir"])?;
    let out = out.strip_suffix(b"\n").unwrap_or(&out);
    Ok(OsStr::from_bytes(out).into())
}

fn with_index(root: &Path, index: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = repo::command(root);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let out = command
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(args)
        .output()
        .map_err(|e| format!("Could not run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(repo::message(&out.stderr))
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim_end().to_owned()
}

/// Raw records of a diff: the fields before the path, and the path.
fn records(bytes: &[u8]) -> Vec<(Vec<&[u8]>, &[u8])> {
    let mut fields = bytes.split(|&b| b == 0);
    let mut found = vec![];
    while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
        let change = change.strip_prefix(b":").unwrap_or(change);
        found.push((change.split(|&b| b == b' ').collect(), path));
    }
    found
}

const RAW: [&str; 5] = [
    "--raw",
    "-z",
    "--no-renames",
    "--no-abbrev",
    "--ignore-submodules=none",
];

pub fn inspect(root: &Path, index: Option<&Path>, amend: bool) -> Result<Snapshot, String> {
    let head = repo::line(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]);
    let branch = repo::line(root, &["symbolic-ref", "--quiet", "HEAD"]);
    let tree = repo::head_or_empty(root)?;
    let mut args = vec!["diff-index", "--cached", "--ita-invisible-in-index"];
    args.extend(RAW);
    args.push(&tree);
    let raw = with_index(root, index, &args)?;
    let mut hash = DefaultHasher::new();
    (&head, &branch, &raw).hash(&mut hash);
    let (mut staged, mut conflicts) = (vec![], HashSet::new());
    for (fields, path) in records(&raw) {
        let [_, mode, _, new, status] = fields[..] else {
            return Err("Invalid git diff record".into());
        };
        if status == b"U" {
            conflicts.insert(path);
            continue;
        }
        staged.push(Staged {
            status: String::from_utf8_lossy(status).into_owned(),
            path: OsStr::from_bytes(path).into(),
            content: [mode, new].concat(),
        });
    }
    staged.retain(|s| !conflicts.contains(s.path.as_os_str().as_bytes()));
    let dir = git_dir(root)?;
    let has = |name: &str| dir.join(name).exists();
    let state = if has("MERGE_HEAD") {
        State::Merge
    } else if has("rebase-merge/amend") {
        State::RebaseEdit
    } else if has("rebase-merge") || has("rebase-apply/rebasing") {
        State::Rebase
    } else if has("CHERRY_PICK_HEAD") {
        State::CherryPick
    } else if has("REVERT_HEAD") {
        State::Revert
    } else {
        State::Clean
    };
    let prepared = ["SQUASH_MSG", "MERGE_MSG"]
        .into_iter()
        .filter(|_| state != State::RebaseEdit)
        .find_map(|name| message_file(&dir.join(name)));
    let last = match &head {
        Some(_) => Some(last(root, amend)?),
        None => None,
    };
    let signs = repo::line(root, &["config", "--type=bool", "--get", "commit.gpgsign"])
        .filter(|on| on == "true")
        .map(|_| repo::line(root, &["config", "--get", "gpg.format"]).unwrap_or("openpgp".into()));
    Ok(Snapshot {
        head,
        branch: branch.map(|b| b.strip_prefix("refs/heads/").unwrap_or(&b).to_owned()),
        staged,
        conflicts: conflicts.len(),
        state,
        prepared,
        last,
        signs,
        print: hash.finish(),
    })
}

fn last(root: &Path, amend: bool) -> Result<Last, String> {
    let args = [
        "show",
        "--no-patch",
        "--encoding=UTF-8",
        "--format=%h%n%B",
        "HEAD",
    ];
    let shown = text(repo::read(root, &args)?);
    let (short, message) = shown.split_once('\n').unwrap_or((&shown, ""));
    let published = || {
        let name = [
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ];
        let upstream = repo::line(root, &name).filter(|_| {
            let args = ["merge-base", "--is-ancestor", "HEAD", "@{upstream}"];
            repo::read(root, &args).is_ok()
        });
        upstream.or_else(|| {
            let args = [
                "for-each-ref",
                "--contains=HEAD",
                "--count=1",
                "--format=%(refname:short)",
                "refs/remotes",
            ];
            repo::line(root, &args)
        })
    };
    Ok(Last {
        short: short.into(),
        message: message.into(),
        published: if amend { published() } else { None },
    })
}

/// Git adds notes for its own editor as lines that begin with #.
fn message_file(path: &Path) -> Option<String> {
    let mut bytes = vec![];
    let file = File::open(path).ok()?;
    file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let lines = text.lines().take_while(|l| !l.contains(">8 ---"));
    let lines: Vec<_> = lines.filter(|l| !l.starts_with('#')).collect();
    let text = lines.join("\n").trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// How two snapshots differ, in a few words.
pub fn difference(old: &Snapshot, new: &Snapshot) -> String {
    let mut parts = vec![];
    let mut name = |label: &str, paths: Vec<&Staged>| {
        if let Some(first) = paths.first() {
            let more = match paths.len() {
                1 => String::new(),
                n => format!(" and {} more", n - 1),
            };
            parts.push(format!("{label} {}{more}", first.path.to_string_lossy()));
        }
    };
    let find = |list: &Snapshot| -> std::collections::HashMap<PathBuf, Staged> {
        let staged = list.staged.iter();
        staged.map(|s| (s.path.clone(), s.clone())).collect()
    };
    let (was, is) = (find(old), find(new));
    let added = new.staged.iter().filter(|s| !was.contains_key(&s.path));
    name("added", added.collect());
    let gone = old.staged.iter().filter(|s| !is.contains_key(&s.path));
    name("removed", gone.collect());
    let other = new.staged.iter();
    let other = other.filter(|s| was.get(&s.path).is_some_and(|o| o != *s));
    name("other contents in", other.collect());
    if (&old.head, &old.branch) != (&new.head, &new.branch) {
        parts.insert(0, "HEAD moved".into());
    }
    parts.join(", ")
}

pub struct Order {
    pub repo: Repo,
    pub message: String,
    pub amend: bool,
    /// What the user saw when they asked.
    pub print: u64,
}

#[derive(Debug, PartialEq)]
pub enum End {
    Done {
        short: String,
        subject: String,
        /// Something about the index the user should know.
        note: Option<String>,
    },
    /// Nothing ran, because the staged files are not the ones shown.
    Changed(Box<Snapshot>),
    Stopped,
    Failed(String),
}

/// A commit in progress. Dropping it does not stop it.
pub struct Run {
    stop: Arc<AtomicBool>,
    pub output: Arc<Mutex<Output>>,
    end: mpsc::Receiver<End>,
}

impl Run {
    pub fn start(order: Order) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let output = Arc::new(Mutex::new(Output::default()));
        let (send, end) = mpsc::channel();
        let (flag, sink) = (stop.clone(), output.clone());
        thread::spawn(move || {
            let result = commit(&order, &flag, &sink);
            let _ = send.send(result.unwrap_or_else(End::Failed));
        });
        Self { stop, output, end }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn end(&self) -> Option<End> {
        match self.end.try_recv() {
            Ok(end) => Some(end),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(End::Failed("The commit was interrupted".into())),
        }
    }

    /// Stop before the window closes, so that no hook goes on unseen.
    pub fn finish(&self, limit: Duration) {
        self.stop();
        let _ = self.end.recv_timeout(limit);
    }
}

fn commit(order: &Order, stop: &AtomicBool, output: &Arc<Mutex<Output>>) -> Result<End, String> {
    order.repo.verify()?;
    let root = order.repo.root();
    let dir = git_dir(&root)?;
    // Beside the index, where Git keeps its own temporary ones.
    let temp = tempfile::Builder::new()
        .prefix("slc-commit-")
        .tempdir_in(&dir)
        .map_err(|e| format!("Cannot write to {} · {e}", dir.display()))?;
    let index = temp.path().join("index");
    copy(&dir.join("index"), &index).map_err(|e| format!("Cannot copy the index · {e}"))?;
    let shown = inspect(&root, Some(&index), order.amend)?;
    if shown.print != order.print || shown.conflicts > 0 {
        return Ok(End::Changed(Box::new(shown)));
    }
    let before = text(with_index(&root, Some(&index), &["write-tree"])?);

    let mut command = repo::command(&root);
    // Lines that begin with # belong to the message, whatever the settings say.
    command.args(["commit", "--quiet", "--cleanup=whitespace", "--file=-"]);
    if order.amend {
        command.arg("--amend");
    }
    let failed = |e: io::Error| format!("Could not run git: {e}");
    let (mut reader, writer) = io::pipe().map_err(failed)?;
    command
        .env("GIT_INDEX_FILE", &index)
        .stdin(Stdio::piped())
        .stdout(writer.try_clone().map_err(failed)?)
        .stderr(writer);
    let mut child = command.spawn().map_err(failed)?;
    // The parent's copies of the pipe would keep the reader waiting.
    drop(command);
    if let Some(mut stdin) = child.stdin.take() {
        // Git reads it after the first hook, so a long message has to wait. A
        // failure shows in what Git prints.
        let message = order.message.clone();
        thread::spawn(move || drop(stdin.write_all(message.as_bytes())));
    }
    let (closed, drained) = mpsc::channel::<()>();
    let sink = output.clone();
    thread::spawn(move || {
        let _closed = closed;
        let mut buffer = [0; 8192];
        while let Ok(n @ 1..) = reader.read(&mut buffer) {
            sink.lock().unwrap().push(&buffer[..n]);
        }
    });
    let status = wait(&mut child, stop).map_err(failed)?;
    // A program a hook left behind can hold the pipe open for ever.
    let _ = drained.recv_timeout(Duration::from_secs(1));

    let head = repo::line(
        &root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    );
    let tree = repo::line(&root, &["rev-parse", "--verify", "--quiet", "HEAD^{tree}"]);
    let committed = status.success() || {
        // It can be stopped after the commit is made, in a later hook.
        let staged = with_index(&root, Some(&index), &["write-tree"]).map(text);
        head != shown.head && tree.is_some() && staged.ok() == tree
    };
    if !committed {
        if stop.load(Ordering::Relaxed) {
            return Ok(End::Stopped);
        }
        let lines = output.lock().unwrap().lines();
        let hint = explain(&lines, shown.signs.as_deref()).map(str::to_owned);
        let reason = || match status.code() {
            Some(code) => format!("Failed with status {code}. Nothing was committed."),
            None => "Ended by a signal. Nothing was committed.".into(),
        };
        return Ok(End::Failed(hint.unwrap_or_else(reason)));
    }
    let note = tree.and_then(|tree| bring_back(&root, &before, &tree).err());
    let named = [
        "show",
        "--no-patch",
        "--encoding=UTF-8",
        "--format=%h%n%s",
        "HEAD",
    ];
    let shown = repo::read(&root, &named).map(text).unwrap_or_default();
    let (short, subject) = shown.split_once('\n').unwrap_or((&shown, ""));
    Ok(End::Done {
        short: short.into(),
        subject: subject.into(),
        note,
    })
}

/// Before the first commit there may be no index yet. The time decides which
/// files Git compares by content, so the copy keeps it.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = match File::open(from) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let time = source.metadata()?.modified()?;
    let mut target = fs::File::create(to)?;
    io::copy(&mut source, &mut target)?;
    target.set_modified(time)
}

/// Stopping asks Git and its hooks to end, then ends what is left of them.
/// Git removes its locks when it is asked.
fn wait(child: &mut Child, stop: &AtomicBool) -> io::Result<std::process::ExitStatus> {
    let group = child.id() as nix::libc::pid_t;
    // SAFETY: a signal to the group this child leads. It is not reaped yet, so
    // no other process can have its number.
    let signal = |kind| unsafe { nix::libc::killpg(group, kind) };
    let mut asked: Option<Instant> = None;
    loop {
        let ended = exited(group)?;
        match asked {
            None if stop.load(Ordering::Relaxed) && !ended => {
                signal(nix::libc::SIGTERM);
                asked = Some(Instant::now());
            }
            Some(at) => {
                let grace = Duration::from_millis(if ended { 1000 } else { 5000 });
                if at.elapsed() >= grace {
                    signal(nix::libc::SIGKILL);
                    return child.wait();
                }
            }
            None if ended => return child.wait(),
            None => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the child ended, without reaping it.
fn exited(pid: nix::libc::pid_t) -> io::Result<bool> {
    use nix::libc::{P_PID, WEXITED, WNOHANG, WNOWAIT, siginfo_t, waitid};
    // SAFETY: waitid fills the zeroed structure, which stays zero while the
    // child runs.
    unsafe {
        let mut info: siginfo_t = std::mem::zeroed();
        if waitid(P_PID, pid as _, &mut info, WEXITED | WNOHANG | WNOWAIT) == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.si_pid() != 0)
    }
}

/// A hook that formats files stages the result in the copy. Take that over
/// for every path nobody else has staged since.
fn bring_back(root: &Path, before: &str, after: &str) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    let mut args = vec!["diff-tree", "-r"];
    args.extend(RAW);
    args.extend([before, after]);
    let changed = repo::read(root, &args)?;
    let mut args = vec!["diff-index", "--cached"];
    args.extend(RAW);
    args.push(before);
    let since = repo::read(root, &args)?;
    let since: HashSet<_> = records(&since).into_iter().map(|(_, path)| path).collect();
    let mut lines = vec![];
    for (fields, path) in records(&changed) {
        if let [_, mode, _, new, _] = fields[..]
            && !since.contains(path)
        {
            lines.extend([mode, b" ", new, b"\t", path, b"\0"].concat());
        }
    }
    if lines.is_empty() {
        return Ok(());
    }
    repo::update(root, &["update-index", "-z", "--index-info"], &lines).map_err(|e| {
        let why = match e {
            Failure::Busy(text) | Failure::Other(text) => text,
        };
        format!("A hook changed files in this commit. Stage them again to match it. {why}")
    })
}

/// What to do about failures whose own message does not help here.
fn explain(output: &[String], signs: Option<&str>) -> Option<&'static str> {
    let has = |words: &[&str]| output.iter().any(|l| words.iter().any(|w| l.contains(w)));
    if has(&[
        "gpg failed to sign",
        "failed to write commit object",
        "Couldn't sign",
    ]) || signs.is_some() && has(&["passphrase", "pinentry", "incorrect signature"])
    {
        return Some(match signs {
            Some("ssh") => {
                "Signing failed. No passphrase can be typed here. Run ssh-add in a shell, then commit again."
            }
            _ => {
                "Signing failed. No passphrase can be typed here. Sign something in a shell to unlock the key, for example echo | gpg --clearsign, then commit again."
            }
        });
    }
    if has(&["index.lock", "HEAD.lock", "cannot lock ref"]) {
        return Some("Another Git command is using this repository. Commit again when it is done.");
    }
    if has(&[
        "Please tell me who you are",
        "empty ident name",
        "unable to auto-detect email",
    ]) {
        return Some("Git does not know your name yet. Set user.name and user.email in a shell.");
    }
    None
}

#[cfg(test)]
mod tests;
