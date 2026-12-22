//! Remove a worktree: look at what would be lost, let the user decide, then
//! end its sessions and hand the folder to `git worktree remove`. A record
//! made before Git starts lets an interrupted removal continue.
pub mod dialog;
mod look;
mod mounts;
mod record;

pub use look::{Kind, Report, absent, look, squashed};

use crate::{
    create,
    project_settings::Settings,
    sessions, setup,
    state_file::{Directory, StateFile},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::{fd::AsFd, unix::process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Act, Request, SessionId};

/// What the user decided after reading the report.
#[derive(Clone, Default)]
pub struct Choice {
    pub delete_branch: bool,
    /// The archive command to run first, already approved.
    pub archive: Option<String>,
    /// Show the archive command's output to the person at the terminal. The
    /// window keeps the end of it for its error instead.
    pub inherit: bool,
}

/// For whoever waits: what happens now, and a way to stop the archive command.
#[derive(Default)]
pub struct Progress {
    pub step: Mutex<String>,
    pub cancel: AtomicBool,
}

impl Progress {
    fn say(&self, step: &str) {
        step.clone_into(&mut self.step.lock().unwrap());
    }
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The worktree is not as it was when the user decided.
    Changed(String),
    /// The archive command failed, with the end of its output.
    Archive(String),
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

/// Returns notes about what stayed.
pub fn run(
    report: &Report,
    choice: &Choice,
    settings: &Settings,
    state: &Path,
    progress: &Progress,
) -> Result<Vec<String>, Failure> {
    let project = &report.tree.project;
    let root = &report.tree.root;
    let check = || {
        let now = look(root, Some(project), settings, state)?;
        match now.beyond(report) {
            Some(what) => Err(Failure::Changed(what)),
            None => Ok(now),
        }
    };
    progress.say("Checking the worktree again…");
    let mut now = check()?;
    if !now.sessions.is_empty() {
        progress.say("Ending its sessions…");
        end(&now.sessions).map_err(|e| format!("Could not end the sessions · {e}"))?;
        // A program may save or commit something as it ends.
        now = check()?;
    }
    if report.leftover {
        progress.say("Removing the leftover…");
        record::leftover(state, root)?;
        return finish(report, choice, state);
    }
    if let Some(text) = &choice.archive
        && !report.missing
    {
        progress.say("Running the archive command…");
        archive(report, settings, text, choice.inherit, progress)?;
        // Git would not check what it is told to give up.
        now = check()?;
    }
    progress.say("Removing the folder…");
    record::add(state, report, choice.delete_branch)?;
    let mut git = create::git(project);
    git.args(["worktree", "remove"]);
    // Git checks for changes again, except where the user gave them up.
    if !now.status.is_empty() || now.submodules {
        git.arg("--force");
    }
    if let Err(error) = create::run(git.arg("--").arg(root)) {
        let registered = look::entries(project)?.iter().any(|e| e.root == *root);
        return Err(Failure::Other(if registered {
            record::remove(state, root)?;
            error
        } else {
            format!(
                "{error}. Git no longer lists the worktree, but files are left. Remove it again to finish"
            )
        }));
    }
    finish(report, choice, state)
}

fn finish(report: &Report, choice: &Choice, state: &Path) -> Result<Vec<String>, Failure> {
    let mut notes = vec![];
    if choice.delete_branch
        && let Some(branch) = &report.branch
    {
        let project = &report.tree.project;
        match look::tip(project, branch) {
            // Someone else deleted it, or an earlier attempt did.
            None => {}
            Some(tip) if tip != report.head => {
                notes.push(format!("Branch {branch} has moved since, so it was kept"))
            }
            Some(_) => drop(
                create::run(create::git(project).args(["branch", "-D", "--quiet", "--", branch]))
                    .map_err(|e| format!("The worktree is gone, the branch is not · {e}"))?,
            ),
        }
    }
    record::remove(state, &report.tree.root)?;
    Ok(notes)
}

/// A session the user saw: its number, name and process.
pub type Seen = (u64, String, Option<String>);

/// End sessions by number, if they still are the ones the user saw.
pub fn end_named(sessions: &[Seen]) -> io::Result<()> {
    let mut socket = sessions::connect()?;
    let list = sessions::list(&mut socket)?;
    let asked = |s: &&wire::SessionInfo| {
        let name = sessions::display_name(s);
        let process = || crate::ports::Process::read(s.pid?)?.identity();
        let same = |(id, n, identity): &Seen| {
            *id == s.id.0 && *n == name && (identity.is_none() || *identity == process())
        };
        s.ended.is_none() && sessions.iter().any(same)
    };
    let running = list.iter().filter(asked).map(|s| look::Running {
        id: s.id.0,
        pid: s.pid,
        name: sessions::display_name(s),
    });
    end(&running.collect::<Vec<_>>())
}

/// Ends the programs and waits until the daemon no longer lists them.
fn end(running: &[look::Running]) -> io::Result<()> {
    let mut socket = sessions::connect()?;
    for session in running {
        let id = SessionId(session.id);
        wire::write(&mut socket, &Request::numbered(id, Act::Kill))?;
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        // One that ended by itself is answered with an error. The list tells.
        let list = match sessions::list(&mut socket) {
            Ok(list) => list,
            Err(_) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(40));
                // The daemon may have restarted in place.
                if let Ok(new) = sessions::connect() {
                    socket = new;
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        let left =
            |s: &&wire::SessionInfo| s.ended.is_none() && running.iter().any(|r| r.id == s.id.0);
        let Some(session) = list.iter().find(left) else {
            return Ok(());
        };
        if Instant::now() > deadline {
            let error = format!("{} is still running", session.name);
            return Err(io::Error::new(io::ErrorKind::TimedOut, error));
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn archive(
    report: &Report,
    settings: &Settings,
    text: &str,
    inherit: bool,
    progress: &Progress,
) -> Result<(), Failure> {
    let failed = |e: io::Error| Failure::Archive(format!("Could not run it · {e}"));
    let mut log = tempfile::tempfile().map_err(failed)?;
    let output = || -> io::Result<Stdio> {
        Ok(if inherit {
            io::stderr().as_fd().try_clone_to_owned()?.into()
        } else {
            log.try_clone()?.into()
        })
    };
    let mut command = Command::new("sh");
    command
        .args(["-ec", text])
        .current_dir(&report.tree.root)
        .stdin(Stdio::null())
        .stdout(output().map_err(failed)?)
        .stderr(output().map_err(failed)?);
    let mut vars = settings.environment();
    vars.extend(setup::variables(&report.tree));
    for var in &vars {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let at = var.iter().position(|&b| b == b'=').unwrap_or(var.len());
        let value = var.get(at + 1..).unwrap_or_default();
        command.env(OsStr::from_bytes(&var[..at]), OsStr::from_bytes(value));
    }
    if !inherit {
        // A group of its own, so that stopping it reaches what it started.
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(failed)?;
    let mut stopped: Option<Instant> = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        if !inherit && progress.cancel.load(Relaxed) {
            let since = *stopped.get_or_insert_with(Instant::now);
            let signal = if since.elapsed() < Duration::from_secs(2) {
                nix::libc::SIGTERM
            } else {
                nix::libc::SIGKILL
            };
            // SAFETY: the child is not reaped yet, so its group is still its own.
            unsafe { nix::libc::killpg(child.id() as i32, signal) };
        }
        thread::sleep(Duration::from_millis(40));
    };
    if status.success() {
        return Ok(());
    }
    let mut message = if stopped.is_some() {
        "Stopped".to_owned()
    } else {
        format!("It ended with {status}")
    };
    if !inherit {
        message += &format!("\n{}", tail(&mut log));
    }
    Err(Failure::Archive(message))
}

fn tail(log: &mut File) -> String {
    const MOST: u64 = 4096;
    let mut bytes = vec![];
    let length = log.metadata().map_or(0, |m| m.len());
    let _ = log.seek(SeekFrom::Start(length.saturating_sub(MOST)));
    let _ = log.take(MOST).read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

#[cfg(test)]
mod tests;
