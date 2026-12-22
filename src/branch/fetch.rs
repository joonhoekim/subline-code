//! Fetching by itself, when the user turned it on. Only for the repository
//! whose changes are on screen, and never more often than the setting says,
//! however many windows are open.
use super::{command, config::Config, explain::explain, inspect};
use crate::{
    App,
    background::{Job, Pace},
    changes::{child, output::Output, repo, repo::Repo},
    settings::{Kind, Setting},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, SystemTime},
};

pub const EVERY: Setting = Setting {
    key: "fetch_minutes",
    name: "Fetch by itself",
    description: "Minutes between fetches while Changes shows",
    kind: Kind::Choice {
        values: &["off", "5", "15", "30", "60"],
        labels: &["Off", "5", "15", "30", "60"],
    },
    default: 0,
};

const MINUTES: [u64; 5] = [0, 5, 15, 30, 60];

/// The worktrees and windows of a repository share this file. It changes with
/// every attempt and contains the time of the last fetch that worked.
fn stamp(root: &Path) -> Result<PathBuf, String> {
    let dir = repo::line(root, &["rev-parse", "--git-common-dir"]);
    Ok(root
        .join(dir.ok_or("Not a Git checkout")?)
        .join("slc-fetched"))
}

/// A stamp that cannot be written only makes the next fetch come early.
pub fn mark(root: &Path, worked: bool) {
    let Ok(path) = stamp(root) else { return };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let text = if worked {
        now.map_or(0, |t| t.as_secs()).to_string()
    } else {
        fs::read_to_string(&path).unwrap_or_default()
    };
    let _ = fs::write(path, text);
}

pub fn last(root: &Path) -> Option<SystemTime> {
    let text = fs::read_to_string(stamp(root).ok()?).ok()?;
    let seconds = Duration::from_secs(text.trim().parse().ok()?);
    SystemTime::UNIX_EPOCH.checked_add(seconds)
}

pub struct FetchJob {
    every: Duration,
    repos: Vec<Repo>,
}

pub struct Fetched {
    /// The repositories that were due, with the reason of a failure.
    done: Vec<(PathBuf, Option<String>)>,
}

impl Job for FetchJob {
    type Reply = Fetched;
    const PACE: Pace = Pace::fixed(Duration::from_secs(20));

    fn visible(app: &App) -> Option<Self> {
        let minutes = MINUTES[app.preferences.choice(&EVERY)];
        let repos = if minutes > 0 {
            app.branch_repos()
        } else {
            vec![]
        };
        (!repos.is_empty()).then(|| Self {
            every: Duration::from_secs(minutes * 60),
            repos,
        })
    }

    fn read(self) -> Fetched {
        let due = |repo: Repo| {
            let root = repo.root();
            repo.verify().ok()?;
            let last = stamp(&root).ok()?.metadata().and_then(|m| m.modified());
            let age = last.ok().map(|at| SystemTime::now().duration_since(at));
            // A time in the future would stop it for good.
            if age.is_some_and(|age| age.is_ok_and(|age| age < self.every)) {
                return None;
            }
            let result = fetch(&root);
            Some((root, result.err()))
        };
        Fetched {
            done: self.repos.into_iter().filter_map(due).collect(),
        }
    }

    fn apply(reply: Fetched, app: &mut App) -> bool {
        let changed = !reply.done.is_empty();
        for (root, failure) in reply.done {
            app.fetched(&root, failure);
        }
        changed
    }
}

fn fetch(root: &Path) -> Result<(), String> {
    // Marked first, so that a remote that fails is not asked all the time.
    mark(root, false);
    let remotes = inspect(root, None)?.fetches();
    if remotes.is_empty() {
        return Ok(());
    }
    let mut command = command::git(root, &Config::read(root)?, true);
    // A shell may be about to use FETCH_HEAD.
    command.args(["fetch", "--quiet", "--no-write-fetch-head", "--multiple"]);
    command.args(&remotes);
    let output = Arc::new(Mutex::new(Output::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let (ended, end) = std::sync::mpsc::channel::<()>();
    let timer = stop.clone();
    std::thread::spawn(move || {
        // A dead connection must not hold up the fetches of other projects.
        if end.recv_timeout(Duration::from_secs(120))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            timer.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let status = child::run(command, None, &stop, &output);
    drop(ended);
    if status
        .map_err(|e| format!("Could not run git: {e}"))?
        .success()
    {
        mark(root, true);
        return Ok(());
    }
    let lines = output.lock().unwrap().lines();
    Err(explain(root, &lines).unwrap_or("The fetch failed".into()))
}
