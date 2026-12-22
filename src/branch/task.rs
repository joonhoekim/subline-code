//! What a person can ask for on the branch page. Each task compares the
//! repository with what was on screen first, because an agent may work in it
//! at the same time, and names commits by their hash where Git allows it.
use super::{
    Destination, Snapshot, Target, command, commits,
    config::Config,
    conflict::{self, Side},
    explain::explain,
    fetch, inspect,
    operation::Kind,
    short, without_password,
};
use crate::changes::{
    base, child,
    output::Output,
    repo::{self, Failure, Repo},
};
use std::{
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// The branch that a rebase or merge brings in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum With {
    Upstream,
    Base,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Continue,
    Skip,
    Abort,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Start {
    /// A branch that exists here.
    Local(String),
    /// A branch of a remote, which the new one follows.
    Remote { full: String, name: String },
    /// A new branch at a commit. `from` is the branch it starts from.
    New {
        name: String,
        at: String,
        from: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Task {
    Fetch,
    /// Fetch, then ask about a rebase or a merge.
    Look(With),
    Pull,
    /// Fetch, then pull or push what the fetch leaves to do.
    Sync,
    Push(Target),
    /// Replace what the remote branch has.
    Force(Target),
    Rebase(With),
    Merge(With),
    Go(Kind, Step),
    Take(PathBuf, Side),
    Switch(Start),
    /// Compare with this reference, or with the default again.
    Compare(Option<String>),
}

impl Task {
    pub fn doing(&self) -> String {
        match self {
            Self::Fetch | Self::Look(_) => "Fetching".into(),
            Self::Pull => "Pulling".into(),
            Self::Sync => "Syncing".into(),
            Self::Push(to) => format!("Pushing to {}", to.label()),
            Self::Force(to) => format!("Force pushing to {}", to.label()),
            Self::Rebase(_) => "Rebasing".into(),
            Self::Merge(_) => "Merging".into(),
            Self::Go(kind, step) => match step {
                Step::Continue => format!("Continuing the {}", kind.name()),
                Step::Skip => "Skipping the commit".into(),
                Step::Abort => format!("Aborting the {}", kind.name()),
            },
            Self::Take(..) => "Resolving".into(),
            Self::Switch(_) => "Switching".into(),
            Self::Compare(_) => "Saving".into(),
        }
    }
}

pub struct Order {
    pub repo: Repo,
    pub task: Task,
    /// What the user saw when they asked.
    pub shown: Arc<Snapshot>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Done(String),
    /// Ask how to join two branches that went apart. The text says why the
    /// fetch before it failed, if it did.
    Ask(With, Option<String>),
    /// Git stopped and waits for the user to go on.
    Paused(String),
    /// Nothing ran, because the repository is not as it was shown.
    Changed(String),
    Stopped(String),
    Failed(String),
}

/// What a task leaves behind.
pub struct Outcome {
    pub end: End,
    pub shown: Result<Snapshot, String>,
}

/// A task in progress. Dropping it does not stop it.
pub struct Run {
    pub task: Task,
    stop: Arc<AtomicBool>,
    pub output: Arc<Mutex<Output>>,
    end: mpsc::Receiver<Outcome>,
}

impl Run {
    pub fn start(order: Order) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let output = Arc::new(Mutex::new(Output::default()));
        let (send, end) = mpsc::channel();
        let task = order.task.clone();
        let work = Work {
            root: order.repo.root(),
            order,
            stop: stop.clone(),
            output: output.clone(),
        };
        thread::spawn(move || {
            let result = work.run();
            let shown = inspect(&work.root, Some(&work.order.shown));
            let end = work.finish(result, shown.as_ref().ok());
            let _ = send.send(Outcome { end, shown });
        });
        Self {
            task,
            stop,
            output,
            end,
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn end(&self) -> Option<Outcome> {
        match self.end.try_recv() {
            Ok(end) => Some(end),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => {
                let text = "Git was interrupted".to_owned();
                Some(Outcome {
                    end: End::Failed(text.clone()),
                    shown: Err(text),
                })
            }
        }
    }

    /// Stop before the window closes, so that nothing goes on unseen.
    pub fn finish(&self, limit: Duration) {
        self.stop();
        let _ = self.end.recv_timeout(limit);
    }
}

struct Work {
    order: Order,
    root: PathBuf,
    stop: Arc<AtomicBool>,
    output: Arc<Mutex<Output>>,
}

/// What ended a task early.
enum Halt {
    /// A Git command failed. Its output says why.
    Git,
    End(End),
}

impl From<String> for Halt {
    fn from(text: String) -> Self {
        Self::End(End::Failed(text))
    }
}

impl From<&str> for Halt {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<Failure> for Halt {
    fn from(failure: Failure) -> Self {
        let (Failure::Busy(text) | Failure::Other(text)) = failure;
        text.into()
    }
}

fn changed(text: impl Into<String>) -> Halt {
    Halt::End(End::Changed(text.into()))
}

impl Work {
    fn git(&self, args: &[&str]) -> Result<ExitStatus, Halt> {
        // A cancel can arrive between two commands.
        if self.stopped() {
            return Err(Halt::Git);
        }
        let config = Config::read(&self.root)?;
        let mut command = command::git(&self.root, &config, false);
        command.args(args);
        let shown: Vec<_> = args.iter().map(|a| without_password(a)).collect();
        let shown = format!("$ git {}\n", shown.join(" "));
        self.output.lock().unwrap().push(shown.as_bytes());
        let status = child::run(command, None, &self.stop, &self.output);
        Ok(status.map_err(|e| format!("Could not run git: {e}"))?)
    }

    fn must(&self, args: &[&str]) -> Result<(), Halt> {
        if self.git(args)?.success() {
            Ok(())
        } else {
            Err(Halt::Git)
        }
    }

    fn look(&self) -> Result<Snapshot, Halt> {
        Ok(inspect(&self.root, Some(&self.order.shown))?)
    }

    /// The repository now, if the branch is still where it was shown.
    fn current(&self) -> Result<Snapshot, Halt> {
        let (now, shown) = (self.look()?, &self.order.shown);
        if now.branch != shown.branch {
            let name = now.branch.as_deref().unwrap_or("no branch");
            return Err(changed(format!(
                "The worktree is on {name} now. Nothing was done."
            )));
        }
        if now.head != shown.head {
            return Err(changed(
                "The branch has other commits than the ones shown. Nothing was done. Look at them, then try again.",
            ));
        }
        if let Some(new) = now.operation.as_ref().filter(|_| shown.operation.is_none()) {
            return Err(changed(format!(
                "A {} began in the meantime. Nothing was done.",
                new.kind.name()
            )));
        }
        Ok(now)
    }

    fn fetch(&self) -> Result<(), Halt> {
        let remotes = self.order.shown.fetches();
        if remotes.is_empty() {
            return Err("This repository has no remote".to_owned().into());
        }
        let mut args = vec!["fetch", "--progress"];
        if remotes.len() > 1 {
            args.push("--multiple");
        }
        args.push("--");
        args.extend(remotes.iter().map(String::as_str));
        self.must(&args)?;
        fetch::mark(&self.root, true);
        Ok(())
    }

    /// The commit and the name of what a rebase or merge brings in.
    fn other(&self, now: &Snapshot, with: With) -> Result<(String, String), Halt> {
        let find = |s: &Snapshot| match with {
            With::Upstream => {
                let up = s.known_upstream()?;
                let name = up.tracking.as_deref().map(short)?;
                Some((up.tip.clone()?, name.to_owned()))
            }
            With::Base => {
                let base = s.base.as_ref()?;
                Some((base.tip.clone(), base.name().to_owned()))
            }
        };
        let found = find(now).ok_or("There is no branch to bring in".to_owned())?;
        if find(&self.order.shown).as_ref() != Some(&found) {
            return Err(changed(format!(
                "{} moved since it was shown. Nothing was done. Look at its commits, then try again.",
                found.1
            )));
        }
        Ok(found)
    }

    fn forward(&self, now: &Snapshot) -> Result<End, Halt> {
        let up = now.known_upstream().and_then(|u| u.tip.clone());
        let tip = up.ok_or("The upstream is not there any more".to_owned())?;
        self.must(&["merge", "--ff-only", &tip])?;
        let up = now.upstream.as_ref().map(place).unwrap_or_default();
        let count = commits(now.incoming.count);
        Ok(End::Done(format!("Pulled {count} from {up}")))
    }

    fn push(&self, now: &Snapshot, to: &Target, force: bool) -> Result<End, Halt> {
        let head = now.head.as_deref().ok_or("There is no commit to push")?;
        let branch = now.branch.as_deref().ok_or("No branch is checked out")?;
        let target = format!("{head}:refs/heads/{}", to.name);
        let mut args = vec!["push", "--progress"];
        let lease;
        if force {
            let tip = to.tip.as_deref().ok_or("There is nothing to replace")?;
            lease = format!("--force-with-lease=refs/heads/{}:{tip}", to.name);
            args.extend([lease.as_str(), "--force-if-includes"]);
        }
        args.extend(["--", to.remote.as_str(), &target]);
        self.must(&args)?;
        // Not --set-upstream: Git takes it only with a branch, which could
        // have more commits by now than the user saw.
        // Only a first push or a choice of the user changes what the branch
        // follows. Settings that push elsewhere keep it.
        let up = now.upstream.as_ref();
        let chosen = matches!(self.order.shown.destination, Destination::Choose(_));
        let follows = up.is_none_or(|u| chosen && u.remote == to.remote && u.name != to.name);
        let mut note = String::new();
        if follows && now.remotes.contains(&to.remote) {
            let key = |name| format!("branch.{branch}.{name}");
            let merge = format!("refs/heads/{}", to.name);
            let set = |name, value: &str| {
                repo::update(&self.root, &["config", &key(name), value], b"").is_ok()
            };
            // The push itself worked, whatever comes of this.
            note = if set("remote", &to.remote) && set("merge", &merge) {
                format!(". {branch} follows it now")
            } else {
                format!(". {branch} could not be set to follow it")
            };
        }
        let label = to.label();
        Ok(End::Done(if force {
            let lost = commits(now.lost.count);
            let new = commits(now.outgoing.count);
            format!("Replaced {lost} on {label} with {new}{note}")
        } else {
            let count = commits(now.outgoing.count);
            match to.tip {
                Some(_) => format!("Pushed {count} to {label}{note}"),
                None => format!("Published {label} with {count}{note}"),
            }
        }))
    }

    fn run(&self) -> Result<End, Halt> {
        self.order.repo.verify()?;
        let shown = &self.order.shown;
        // Two commands that write the same remote references make one fail.
        let _turn = match &self.order.task {
            Task::Fetch
            | Task::Look(_)
            | Task::Pull
            | Task::Sync
            | Task::Push(_)
            | Task::Force(_) => fetch::Turn::take(&self.root, &self.stop),
            _ => None,
        };
        match &self.order.task {
            Task::Fetch => {
                self.fetch()?;
                let now = self.look()?;
                Ok(End::Done(match now.incoming.count {
                    0 => "Fetched".into(),
                    n => format!("Fetched. {} to pull", commits(n)),
                }))
            }
            Task::Look(with) => {
                // Without a network the last known commits still do.
                let failed = match with {
                    With::Base if shown.base.as_ref().is_some_and(|b| b.remote.is_none()) => None,
                    With::Upstream if shown.upstream.as_ref().is_some_and(|u| u.remote == ".") => {
                        None
                    }
                    _ => match self.fetch() {
                        Ok(()) => None,
                        Err(Halt::End(End::Failed(why))) => Some(why),
                        Err(Halt::Git) if !self.stopped() => {
                            let lines = self.output.lock().unwrap().lines();
                            let why = explain(&self.root, &lines);
                            Some(why.unwrap_or("The fetch failed".into()))
                        }
                        Err(halt) => return Err(halt),
                    },
                };
                let now = self.current()?;
                let (name, new) = match with {
                    With::Upstream => {
                        let up = now.known_upstream().map(place);
                        (up.unwrap_or_default(), now.incoming.count)
                    }
                    With::Base => {
                        let base = now.base.as_ref();
                        let name = base.map(|b| b.name().to_owned());
                        (name.unwrap_or_default(), base.map_or(0, |b| b.new.count))
                    }
                };
                if new == 0 {
                    let text = format!("{name} has nothing new");
                    return Ok(match failed {
                        Some(why) => End::Failed(format!("{text} as of the last fetch. {why}")),
                        None => End::Done(text),
                    });
                }
                Ok(End::Ask(*with, failed))
            }
            Task::Pull | Task::Sync => {
                if shown.upstream.as_ref().is_some_and(|u| u.remote != ".") {
                    self.fetch()?;
                }
                let now = self.current()?;
                if now.apart() {
                    return Ok(End::Ask(With::Upstream, None));
                }
                if now.incoming.count > 0 {
                    return self.forward(&now);
                }
                if self.order.task == Task::Sync
                    && now.outgoing.count > 0
                    && now.lost.count == 0
                    && let Some(to) = now.target().filter(|t| t.tip.is_some())
                {
                    return self.push(&now, to, false);
                }
                if self.order.task == Task::Sync && now.outgoing.count > 0 {
                    let count = commits(now.outgoing.count);
                    return Ok(End::Paused(match now.target() {
                        Some(to) if now.lost.count > 0 => format!(
                            "{count} not pushed. {} has commits that are not here.",
                            to.label()
                        ),
                        _ => format!("Nothing to pull. {count} not pushed. Press Push for that."),
                    }));
                }
                Ok(End::Done("Everything is up to date".into()))
            }
            Task::Push(to) => {
                let now = self.current()?;
                self.push(&now, to, false)
            }
            Task::Force(to) => {
                let now = self.current()?;
                if now.target() != Some(to) || now.lost != shown.lost {
                    return Err(changed(format!(
                        "{} moved since it was shown. Nothing was replaced. Look at its commits again.",
                        to.label()
                    )));
                }
                self.push(&now, to, true)
            }
            Task::Rebase(with) => {
                let now = self.current()?;
                let (tip, name) = self.other(&now, *with)?;
                self.must(&["rebase", &tip])?;
                Ok(End::Done(format!("Rebased onto {name}")))
            }
            Task::Merge(with) => {
                let now = self.current()?;
                let (tip, name) = self.other(&now, *with)?;
                let into = now.branch.as_deref().unwrap_or("HEAD");
                let message = format!("Merge {name} into {into}");
                self.must(&["merge", "--no-ff", "--no-edit", "-m", &message, &tip])?;
                Ok(End::Done(format!("Merged {name}")))
            }
            Task::Go(kind, step) => {
                let now = self.look()?;
                let (Some(is), Some(was)) = (&now.operation, &shown.operation) else {
                    return Err(changed(format!("The {} is over already.", kind.name())));
                };
                if !is.same(was) || is.kind != *kind {
                    return Err(changed(format!(
                        "The {} went on meanwhile. Nothing was done.",
                        kind.name()
                    )));
                }
                let lists =
                    |s: &Snapshot| (s.changed.clone(), s.staged.clone(), s.conflicts.clone());
                if *step != Step::Continue && lists(&now) != lists(shown) {
                    return Err(changed(
                        "Other files changed since the question. Nothing was done.",
                    ));
                }
                let how = match step {
                    Step::Continue => "--continue",
                    Step::Skip => "--skip",
                    Step::Abort => "--abort",
                };
                self.must(&[kind.command(), how])?;
                let what = kind.name();
                Ok(End::Done(match step {
                    Step::Abort => format!("The {what} is aborted"),
                    _ => format!("The {what} is finished"),
                }))
            }
            Task::Take(path, side) => {
                let now = self.look()?;
                let name = path.to_string_lossy();
                let mut all = now.conflicts.iter();
                let Some(found) = all.find(|c| c.path == *path) else {
                    return Err(changed(format!("{name} is not in conflict any more.")));
                };
                if !shown.conflicts.contains(found) || now.sides != shown.sides {
                    return Err(changed(format!("{name} is in another conflict now.")));
                }
                conflict::take(&self.root, found, *side)?;
                let module = found.modules[*side as usize].is_some();
                let side = &now.sides[*side as usize];
                Ok(End::Done(if module {
                    format!(
                        "{name} points to the commit of {side}. Its own files are as they were. git submodule update changes them."
                    )
                } else {
                    format!("{name} is as on {side}")
                }))
            }
            Task::Switch(start) => {
                let now = self.current()?;
                let stays = matches!(start, Start::New { at, .. } if Some(at) == now.head.as_ref());
                let new = |p: &&PathBuf| !shown.changed.contains(p);
                if let Some(path) = now.changed.iter().find(new).filter(|_| !stays) {
                    return Err(changed(format!(
                        "{} changed in the meantime. Nothing was done. Look at it, then switch again.",
                        path.display()
                    )));
                }
                match start {
                    Start::Local(name) => {
                        self.must(&["switch", "--no-guess", "--end-of-options", name])?;
                        Ok(End::Done(format!("On {name}")))
                    }
                    Start::Remote { full, name } => {
                        self.must(&["switch", "--track", "-c", name, full])?;
                        Ok(End::Done(format!(
                            "On {name}, which follows {}",
                            short(full)
                        )))
                    }
                    Start::New { name, at, from } => {
                        self.must(&["switch", "--no-track", "-c", name, at])?;
                        if let Some(from) = from {
                            base::remember(&self.root, name, from);
                        }
                        Ok(End::Done(format!("On {name}, a new branch")))
                    }
                }
            }
            Task::Compare(to) => {
                let now = self.look()?;
                let branch = now.branch.filter(|b| Some(b) == shown.branch.as_ref());
                let branch = branch.ok_or_else(|| changed("Another branch is checked out now."))?;
                let key = base::key(&branch);
                match to {
                    Some(full) => {
                        repo::update(&self.root, &["config", "--replace-all", &key, full], b"")?;
                        Ok(End::Done(format!("Compared with {}", short(full))))
                    }
                    None => {
                        // Without an entry there is nothing to take out.
                        if base::chosen(&self.root, &branch).is_some() {
                            repo::update(&self.root, &["config", "--unset-all", &key], b"")?;
                        }
                        Ok(End::Done("Compared with the default branch".into()))
                    }
                }
            }
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Put the end in words, looking at what the repository is like now.
    fn finish(&self, result: Result<End, Halt>, now: Option<&Snapshot>) -> End {
        let failed = matches!(result, Err(Halt::Git));
        let end = match result {
            Ok(end) | Err(Halt::End(end)) => end,
            Err(Halt::Git) => {
                let lines = self.output.lock().unwrap().lines();
                let why = explain(&self.root, &lines);
                End::Failed(why.unwrap_or("Git failed. Its output says why.".into()))
            }
        };
        let moves = matches!(
            self.order.task,
            Task::Rebase(_) | Task::Merge(_) | Task::Go(_, Step::Continue | Step::Skip)
        );
        let waits = now.and_then(|n| n.operation.as_ref()).filter(|_| moves);
        if self.stopped() && failed {
            return End::Stopped(match waits {
                Some(o) => format!("Stopped. The {} still waits.", o.kind.name()),
                None if matches!(self.order.task, Task::Push(_) | Task::Force(_) | Task::Sync) => {
                    "Stopped. The remote can have the commits already. Fetch to see.".into()
                }
                None => "Stopped".into(),
            });
        }
        let Some(operation) = waits else {
            return end;
        };
        let count = now.map_or(0, |n| n.conflicts.len());
        let what = operation.kind.name();
        match end {
            End::Changed(_) => end,
            // Git reports a stop for the user's edits as a success.
            End::Done(_) if count == 0 => End::Paused(format!("The {what} waits for you")),
            _ if count > 0 => End::Paused(format!(
                "{} in conflict. Resolve {}, then continue the {what}.",
                crate::app::staging::files(count),
                if count == 1 { "it" } else { "them" }
            )),
            End::Failed(why) => End::Failed(format!("The {what} still waits. {why}")),
            end => end,
        }
    }
}

/// A branch as the pages name it.
pub fn place(target: &Target) -> String {
    if target.remote == "." {
        target.name.clone()
    } else {
        target.label()
    }
}

/// Reject what `git switch -c` would refuse, while the name is typed.
pub fn check_name(root: &Path, name: &str) -> Result<(), String> {
    let bad = || format!("{name:?} is not a name for a branch");
    if name.starts_with('-') || name.contains("@{") {
        return Err(bad());
    }
    let args = ["check-ref-format", &format!("refs/heads/{name}")];
    repo::read(root, &args).map(drop).map_err(|_| bad())
}
