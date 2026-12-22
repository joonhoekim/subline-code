//! Git commands that change a checkout. They never open a prompt, never run
//! on the input thread and never remove a lock another command holds.
use super::{Checkout, Key, Report, checkout};
use std::{
    collections::HashSet,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, SystemTime},
};

/// One checkout of the Changes panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    folder: PathBuf,
    /// Below a folder that is not a checkout itself. Empty otherwise.
    pub dir: PathBuf,
    id: Option<Checkout>,
}

impl Repo {
    /// A checkout known by name only, from a saved layout.
    pub fn below(folder: &Path, dir: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            dir: dir.to_owned(),
            id: None,
        }
    }

    pub fn root(&self) -> PathBuf {
        if self.dir.as_os_str().is_empty() {
            self.folder.clone()
        } else {
            self.folder.join(&self.dir)
        }
    }

    /// Another repository can take the name between the list and the action.
    pub fn verify(&self) -> Result<(), String> {
        match &self.id {
            Some(id) if checkout(&self.folder, &self.dir)? != *id => {
                Err("Git checkout changed".into())
            }
            _ => Ok(()),
        }
    }
}

impl Report {
    pub fn repo(&self, folder: &Path, group: Option<usize>) -> Repo {
        let group = group.and_then(|i| self.groups.get(i));
        Repo {
            folder: folder.to_owned(),
            dir: group.map(|g| g.dir.clone()).unwrap_or_default(),
            id: group.and_then(|g| g.checkout.clone()),
        }
    }

    /// The checkouts that hold these entries, with paths relative to each.
    pub fn split(&self, folder: &Path, mut keys: Vec<Key>) -> Vec<(Repo, Vec<Key>)> {
        // A rename is one row here and two paths in the index.
        let named: HashSet<_> = keys.iter().collect();
        let renamed = self.items.iter().filter(|c| c.from.is_some());
        let chosen: Vec<_> = renamed.filter(|c| named.contains(&c.key)).collect();
        keys.extend(chosen.into_iter().filter_map(|c| {
            Some(Key {
                path: c.from.clone()?,
                kind: c.key.kind,
            })
        }));
        if self.groups.is_empty() {
            return vec![(self.repo(folder, None), keys)];
        }
        let mut parts = vec![];
        for (i, group) in self.groups.iter().enumerate() {
            let own: Vec<_> = keys
                .iter()
                .filter_map(|key| {
                    Some(Key {
                        path: key.path.strip_prefix(&group.dir).ok()?.to_owned(),
                        kind: key.kind,
                    })
                })
                .collect();
            if !own.is_empty() {
                parts.push((self.repo(folder, Some(i)), own));
            }
        }
        parts
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Another command holds the index. The text says for how long.
    Busy(String),
    Other(String),
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self::Other(text)
    }
}

/// Start in a session of its own. Without a terminal, a password or
/// passphrase question fails at once or opens a window instead of drawing
/// over the workbench and waiting for keys it can never get.
pub fn detached(command: &mut Command) -> &mut Command {
    command.stdin(Stdio::null());
    // SAFETY: setsid is async-signal-safe and only detaches the child.
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

/// Unlike the reading commands this one leaves pathspecs and optional locks
/// alone, because hooks and filters inherit such options.
pub fn command(root: &Path) -> Command {
    let mut command = attached(root);
    detached(&mut command);
    command
}

/// The same for a runner that detaches the program itself. Doing it twice
/// fails.
pub fn attached(root: &Path) -> Command {
    let mut command = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        // gpg-agent would draw its question on this terminal.
        "GPG_TTY",
    ] {
        command.env_remove(key);
    }
    command.env("GIT_TERMINAL_PROMPT", "0").current_dir(root);
    command
}

pub fn message(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    // Git repeats its advice below the first lines.
    let first: Vec<_> = lines.by_ref().take(3).collect();
    first.join(" · ").replace(char::is_control, "�")
}

fn finish(mut command: Command, input: Option<&[u8]>) -> io::Result<Output> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn()?;
    let stdin = child.stdin.take();
    thread::scope(|scope| {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            // A command that stops early reports why on stderr.
            scope.spawn(move || drop(stdin.write_all(input)));
        }
        child.wait_with_output()
    })
}

pub fn read(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    read_with(root, args, None)
}

/// Like `read`, for a command that takes its arguments from a list.
pub fn read_with(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut command = command(root);
    command.args(["--no-optional-locks", "-c", "core.fsmonitor=false"]);
    command.args(args);
    let out = finish(command, input).map_err(|e| format!("Could not run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(message(&out.stderr))
    }
}

/// Like `read`, for one line of text. None when Git has no answer.
pub fn line(root: &Path, args: &[&str]) -> Option<String> {
    let out = read(root, args).ok()?;
    let text = String::from_utf8_lossy(&out);
    Some(text.trim_end_matches('\n').to_owned()).filter(|s| !s.is_empty())
}

/// The absolute path of a file in the Git directory of this checkout.
pub fn git_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let out = read(root, &["rev-parse", "--git-path", name])?;
    let out = out.strip_suffix(b"\n").unwrap_or(&out);
    Ok(root.join(std::ffi::OsStr::from_bytes(out)))
}

/// Change the index. Another command usually holds it for an instant, so wait
/// a little before saying that it is in use.
pub fn update(root: &Path, args: &[&str], input: &[u8]) -> Result<(), Failure> {
    let mut pauses = [100, 200, 400, 800].into_iter();
    loop {
        let mut command = command(root);
        command.args(["-c", "core.fsmonitor=false"]).args(args);
        let out = finish(command, Some(input)).map_err(|e| format!("Could not run git: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        if !locked(&out.stderr) {
            return Err(Failure::Other(message(&out.stderr)));
        }
        match pauses.next() {
            Some(pause) => thread::sleep(Duration::from_millis(pause)),
            None => return Err(Failure::Busy(busy(root))),
        }
    }
}

/// The file name is the part of the message that is never translated.
pub fn locked(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).contains("index.lock")
}

pub fn busy(root: &Path) -> String {
    let text = "Another Git command is using this repository.";
    let age = git_path(root, "index.lock").ok().and_then(|path| {
        let made = path.symlink_metadata().ok()?.modified().ok()?;
        SystemTime::now().duration_since(made).ok()
    });
    match age {
        // A command that crashed leaves its lock behind.
        Some(age) if age.as_secs() >= 60 => format!(
            "{text} Its index.lock is {} min old. If no Git command runs any more, delete that file yourself.",
            age.as_secs() / 60
        ),
        _ => text.into(),
    }
}

/// HEAD, or the empty tree before the first commit.
pub fn head_or_empty(root: &Path) -> Result<String, String> {
    if let Some(head) = line(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]) {
        return Ok(head);
    }
    empty_tree(root)
}

/// Its name depends on the hash the repository uses.
pub fn empty_tree(root: &Path) -> Result<String, String> {
    line(root, &["hash-object", "-t", "tree", "/dev/null"]).ok_or("Cannot read HEAD".into())
}
