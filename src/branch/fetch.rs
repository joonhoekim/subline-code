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
    ffi::OsStr,
    fs::{self, File, TryLockError},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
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

/// A file that all worktrees of a repository share.
fn common(root: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = repo::read(root, &["rev-parse", "--git-common-dir"])?;
    let dir = OsStr::from_bytes(dir.strip_suffix(b"\n").unwrap_or(&dir));
    Ok(root.join(dir).join(name))
}

/// It changes with every attempt and contains the time of the last fetch that
/// worked.
fn stamp(root: &Path) -> Result<PathBuf, String> {
    common(root, "slc-fetched")
}

/// Keeps a fetch by itself and what the user asks for apart, in all windows
/// and worktrees of a repository. Tasks of the user share the lock. The timed
/// fetch wants it alone, and gives it up when somebody writes into the file.
pub struct Turn(File);

impl Drop for Turn {
    fn drop(&mut self) {
        // A concurrent fork can hold a duplicate until exec closes it.
        let _ = self.0.unlock();
    }
}

impl Turn {
    fn open(root: &Path) -> Option<File> {
        let path = common(root, "slc-fetching").ok()?;
        let mut options = File::options();
        let options = options.read(true).write(true).create(true).truncate(false);
        options.open(path).ok()
    }

    /// For a task of the user. Without the file it goes on regardless.
    pub fn take(root: &Path, stop: &AtomicBool) -> Option<Self> {
        let file = Self::open(root)?;
        while !stop.load(Ordering::Relaxed) {
            match file.try_lock_shared() {
                Ok(()) => return Some(Self(file)),
                Err(TryLockError::WouldBlock) => file.set_len(1).ok()?,
                Err(TryLockError::Error(_)) => return None,
            }
            thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// For the timed fetch. None while anything else runs.
    fn alone(root: &Path) -> Option<Self> {
        let file = Self::open(root)?;
        file.try_lock().ok()?;
        file.set_len(0).ok()?;
        Some(Self(file))
    }

    fn wanted(&self) -> bool {
        self.0.metadata().is_ok_and(|m| m.len() > 0)
    }
}

/// Lets a closing window end the fetch that it runs.
#[derive(Default)]
pub struct Timed {
    leaving: AtomicBool,
    running: AtomicBool,
}

impl Timed {
    pub fn finish(&self) {
        self.leaving.store(true, Ordering::Relaxed);
        let end = Instant::now() + Duration::from_secs(2);
        while self.running.load(Ordering::Relaxed) && Instant::now() < end {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Without a stamp the fetch would come again and again, so False prevents it.
pub fn mark(root: &Path, worked: bool) -> bool {
    let Ok(path) = stamp(root) else { return false };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let text = if worked {
        now.map_or(0, |t| t.as_secs()).to_string()
    } else {
        fs::read_to_string(&path).unwrap_or_default()
    };
    fs::write(path, text).is_ok()
}

pub fn last(root: &Path) -> Option<SystemTime> {
    let text = fs::read_to_string(stamp(root).ok()?).ok()?;
    let seconds = Duration::from_secs(text.trim().parse().ok()?);
    SystemTime::UNIX_EPOCH.checked_add(seconds)
}

pub struct FetchJob {
    every: Duration,
    repos: Vec<Repo>,
    timed: Arc<Timed>,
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
            timed: app.branches.timed.clone(),
        })
    }

    fn read(self) -> Fetched {
        let due = |repo: Repo| {
            let root = repo.root();
            repo.verify().ok()?;
            let turn = Turn::alone(&root)?;
            let last = stamp(&root).ok()?.metadata().and_then(|m| m.modified());
            let age = last.ok().map(|at| SystemTime::now().duration_since(at));
            // A time in the future would stop it for good.
            if age.is_some_and(|age| age.is_ok_and(|age| age < self.every)) {
                return None;
            }
            let result = fetch(&root, &turn, &self.timed);
            // It made way for the user or the window closes. Neither is news.
            let result = result.transpose()?;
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

/// None when it was stopped.
fn fetch(root: &Path, turn: &Turn, timed: &Arc<Timed>) -> Result<Option<()>, String> {
    // Marked first, so that a remote that fails is not asked all the time.
    if !mark(root, false) {
        return Ok(None);
    }
    let remotes = inspect(root, None)?.fetches();
    if remotes.is_empty() {
        return Ok(Some(()));
    }
    let mut command = command::git(root, &Config::read(root)?, true);
    // A shell may be about to use FETCH_HEAD.
    command.args([
        "fetch",
        "--quiet",
        "--no-write-fetch-head",
        "--multiple",
        "--",
    ]);
    command.args(&remotes);
    let output = Arc::new(Mutex::new(Output::default()));
    let stop = AtomicBool::new(false);
    // A dead connection must not hold up the fetches of other projects.
    let limit = Instant::now() + Duration::from_secs(120);
    let away = || turn.wanted() || timed.leaving.load(Ordering::Relaxed);
    timed.running.store(true, Ordering::Relaxed);
    let status = thread::scope(|scope| {
        let (ended, end) = mpsc::channel::<()>();
        let (stop, output) = (&stop, &output);
        scope.spawn(move || {
            let wait = || end.recv_timeout(Duration::from_millis(100));
            while wait() == Err(mpsc::RecvTimeoutError::Timeout) {
                if away() || Instant::now() >= limit {
                    stop.store(true, Ordering::Relaxed);
                }
            }
        });
        let status = child::run(command, None, stop, output);
        drop(ended);
        status
    });
    timed.running.store(false, Ordering::Relaxed);
    if status
        .map_err(|e| format!("Could not run git: {e}"))?
        .success()
    {
        mark(root, true);
        return Ok(Some(()));
    }
    if away() {
        return Ok(None);
    }
    let lines = output.lock().unwrap().lines();
    Err(explain(root, &lines).unwrap_or("The fetch failed".into()))
}
