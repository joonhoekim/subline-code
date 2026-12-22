//! What an automation did. The process that owns a run holds a lock on the
//! run's own file, so a record can never claim to be running once the session
//! or the computer is gone.
use super::{
    schedule,
    store::{Locked, Store, failed},
};
use crate::state_file::StateFile;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const RUNS: StateFile = StateFile {
    name: "runs.json",
    label: "Runs",
    limit: 4 * 1024 * 1024,
};
/// Runs that started something, and the ones that did not.
const KEPT: [usize; 2] = [50, 20];
/// A session needs a moment to take over the lock.
const HANDOVER: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Starting,
    Running,
    Succeeded,
    Failed,
    TimedOut,
    /// The user ended it, or a newer run replaced it.
    Stopped,
    /// Its session or the computer went away.
    Interrupted,
    /// The run before it was still going.
    Skipped,
    /// The check said so.
    NotNeeded,
    /// Nothing could start it in time.
    Missed,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::TimedOut => "timed out",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
            Self::Skipped => "skipped",
            Self::NotNeeded => "not needed",
            Self::Missed => "missed",
        }
    }

    pub fn going(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    pub fn failure(self) -> bool {
        matches!(self, Self::Failed | Self::TimedOut | Self::Interrupted)
    }

    fn started(self) -> bool {
        !matches!(self, Self::Skipped | Self::NotNeeded | Self::Missed)
    }
}

/// Times are seconds since 1970.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: u64,
    pub outcome: Outcome,
    /// The time on the schedule. None when a person started it.
    pub due: Option<i64>,
    pub start: i64,
    pub end: Option<i64>,
    #[serde(default)]
    pub note: String,
    pub code: Option<i32>,
    pub session: Option<u64>,
    /// The session's program, to tell it from a later one with its number.
    pub pid: Option<u32>,
    /// When the session was started.
    pub launched: Option<i64>,
    pub folder: Option<String>,
    /// The folder is a worktree made for this run.
    #[serde(default)]
    pub worktree: bool,
    /// Nothing is left to do about that worktree.
    #[serde(default)]
    pub tidy: bool,
    /// The user was told that the automation fails, by this run or by one
    /// before it in the same series.
    #[serde(default)]
    pub told: bool,
    /// The agent's conversation, and the command that opens it again.
    pub conversation: Option<String>,
    pub resume: Option<String>,
}

impl Run {
    pub fn new(id: u64, outcome: Outcome, due: Option<Timestamp>, now: Timestamp) -> Self {
        Self {
            id,
            outcome,
            due: due.map(Timestamp::as_second),
            start: now.as_second(),
            end: (!outcome.going()).then_some(now.as_second()),
            note: String::new(),
            code: None,
            session: None,
            pid: None,
            launched: None,
            folder: None,
            worktree: false,
            tidy: false,
            told: false,
            conversation: None,
            resume: None,
        }
    }

    /// The result and when it was, for a list.
    pub fn text(&self) -> String {
        let at = schedule::show(schedule::second(self.end.unwrap_or(self.start)));
        format!("{} {at}", self.outcome.word())
    }

    /// How long it took, or has taken so far.
    pub fn took(&self, now: Timestamp) -> String {
        let end = match self.end {
            Some(end) => end,
            None if self.outcome.going() => now.as_second(),
            None => return String::new(),
        };
        match (end - self.start).max(0) {
            _ if !self.outcome.started() => String::new(),
            s @ 0..60 => format!("{s}s"),
            s @ 60..3600 => format!("{}m", s / 60),
            s => format!("{}h {}m", s / 3600, s % 3600 / 60),
        }
    }

    pub fn finish(&mut self, outcome: Outcome, note: impl Into<String>) {
        self.outcome = outcome;
        self.note = note.into();
        self.end = Some(Timestamp::now().as_second());
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Runs {
    pub last: u64,
    /// The oldest first.
    pub runs: Vec<Run>,
}

impl Runs {
    pub fn add(&mut self, outcome: Outcome, due: Option<Timestamp>, now: Timestamp) -> &mut Run {
        self.last += 1;
        self.runs.push(Run::new(self.last, outcome, due, now));
        self.runs.last_mut().unwrap()
    }

    pub fn get(&mut self, id: u64) -> Option<&mut Run> {
        self.runs.iter_mut().find(|r| r.id == id)
    }

    /// What the end of a run changes for the user: the first failure of a
    /// series, and the first success after one the user knows of.
    fn news(&mut self, id: u64) -> Option<News> {
        let outcome = self.get(id)?.outcome;
        if !outcome.failure() && outcome != Outcome::Succeeded {
            return None;
        }
        // Runs can overlap, so the last one to end counts. The others say
        // nothing about whether it works.
        let mut others: Vec<_> = self.runs.iter().filter(|r| r.id != id).collect();
        others.sort_by_key(|r| (r.end.unwrap_or(r.start), r.id));
        let known = others
            .iter()
            .rev()
            .take_while(|r| r.outcome != Outcome::Succeeded)
            .any(|r| r.outcome.failure() && r.told);
        if !outcome.failure() {
            return known.then_some(News::Works);
        }
        // Also on one that stays silent, because the oldest are forgotten.
        self.get(id)?.told = true;
        (!known).then_some(News::Fails(outcome))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    Fails(Outcome),
    Works,
}

/// The highest number a run left a file for. A new list must not use one
/// again: a session of that run may still be there.
fn highest(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let number = |e: fs::DirEntry| {
        let name = e.file_name();
        let rest = name.to_str()?.strip_prefix("run-")?;
        rest.split('.').next()?.parse().ok()
    };
    entries.filter_map(number).max().unwrap_or(0)
}

/// Held by whoever is responsible for a run at the moment.
pub struct Hold(File);

impl Drop for Hold {
    fn drop(&mut self) {
        // A program that is just starting can have a copy of the handle.
        let _ = self.0.unlock();
    }
}

pub fn open(path: &Path, create: bool) -> io::Result<File> {
    File::options()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
}

fn held(path: &Path) -> bool {
    let file = open(path, false);
    file.is_ok_and(|f| matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

impl Store {
    pub fn run_file(&self, name: &str, id: u64, kind: &str) -> PathBuf {
        self.folder(name).join(format!("run-{id}.{kind}"))
    }

    /// Waits for the one who hands the run over.
    pub fn hold(&self, name: &str, id: u64) -> Result<Hold, String> {
        let path = self.run_file(name, id, "lock");
        let file = open(&path, true).and_then(|f| f.lock().map(|()| f));
        file.map(Hold).map_err(|e| failed(&path, e))
    }

    /// Whether the process of a run is still there. An agent that finished
    /// keeps its session, and with it this lock.
    pub fn open(&self, name: &str, id: u64) -> bool {
        held(&self.run_file(name, id, "lock"))
    }

    /// The run's session while it is there. The number of one that is gone can
    /// belong to another session.
    pub fn session(&self, name: &str, run: &Run) -> Option<u64> {
        let there = run.outcome.going() || self.open(name, run.id);
        run.session.filter(|_| there)
    }

    fn lost(&self, name: &str, run: &Run) -> bool {
        let recent = |at: i64| (0..HANDOVER).contains(&(Timestamp::now().as_second() - at));
        let coming = run.outcome == Outcome::Starting && run.launched.is_some_and(recent);
        run.outcome.going() && !coming && !self.open(name, run.id)
    }

    fn read_runs(&self, name: &str) -> Result<Runs, String> {
        let dir = self.folder(name);
        let bytes = RUNS
            .read(&dir)
            .map_err(|e| failed(&dir.join(RUNS.name), e))?;
        let Some(bytes) = bytes else {
            return Ok(Runs {
                last: highest(&dir),
                runs: vec![],
            });
        };
        serde_json::from_slice(&bytes).map_err(|e| {
            format!(
                "{} is damaged · {e}. Repair it, or remove it to start a new list",
                dir.join(RUNS.name).display()
            )
        })
    }

    /// The runs as they are now, the oldest first. Nothing is written.
    pub fn runs(&self, name: &str) -> Result<Vec<Run>, String> {
        let mut runs = self.read_runs(name)?.runs;
        for run in &mut runs {
            if self.lost(name, run) {
                interrupt(run);
            }
        }
        Ok(runs)
    }

    /// Write down the runs that were lost since, and return their numbers.
    pub fn settle(&self, name: &str) -> Result<Vec<u64>, String> {
        let lost = |runs: Runs| -> Vec<u64> {
            let lost = runs.runs.iter().filter(|r| self.lost(name, r));
            lost.map(|r| r.id).collect()
        };
        if lost(self.read_runs(name)?).is_empty() {
            return Ok(vec![]);
        }
        let dir = self.lock(name)?;
        let lost = lost(self.read_runs(name)?);
        if !lost.is_empty() {
            dir.save(self, &mut dir.runs(self)?)?;
        }
        Ok(lost)
    }

    /// What to tell the user about a run that ended, written down as told.
    pub fn news(&self, name: &str, id: u64) -> Result<Option<News>, String> {
        if !self.folder(name).exists() {
            return Ok(None);
        }
        let dir = self.lock(name)?;
        let mut runs = dir.runs(self)?;
        let news = runs.news(id);
        dir.save(self, &mut runs)?;
        Ok(news)
    }

    /// Change one run. A run whose automation was removed is left alone.
    pub fn update(&self, name: &str, id: u64, change: impl FnOnce(&mut Run)) -> Result<(), String> {
        if !self.folder(name).exists() {
            return Ok(());
        }
        let dir = self.lock(name)?;
        let mut runs = dir.runs(self)?;
        if let Some(run) = runs.get(id) {
            change(run);
            dir.save(self, &mut runs)?;
        }
        Ok(())
    }
}

fn interrupt(run: &mut Run) {
    run.outcome = Outcome::Interrupted;
    run.note = "Its session or the computer stopped".into();
}

impl Locked {
    /// The runs, with the ones that got lost since as interrupted.
    pub fn runs(&self, store: &Store) -> Result<Runs, String> {
        let mut runs = store.read_runs(self.name())?;
        for run in &mut runs.runs {
            if store.lost(self.name(), run) {
                interrupt(run);
            }
        }
        Ok(runs)
    }

    /// Write the runs and forget the oldest, with their output.
    pub fn save(&self, store: &Store, runs: &mut Runs) -> Result<(), String> {
        let mut room = KEPT;
        let mut gone = vec![];
        let mut kept = vec![];
        for run in runs.runs.drain(..).rev() {
            let room = &mut room[usize::from(!run.outcome.started())];
            if *room > 0 || run.outcome.going() || store.open(self.name(), run.id) {
                *room = room.saturating_sub(1);
                kept.push(run);
            } else {
                gone.push(run.id);
            }
        }
        kept.reverse();
        runs.runs = kept;
        let bytes = serde_json::to_vec_pretty(runs).map_err(|e| e.to_string())?;
        self.write(&RUNS, &bytes)?;
        for id in gone {
            for kind in ["lock", "json", "log"] {
                let _ = fs::remove_file(store.run_file(self.name(), id, kind));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_of_failures_is_told_once_and_so_is_its_end() {
        use Outcome::*;
        let mut runs = Runs::default();
        let mut end = |outcome| {
            let id = runs.add(outcome, None, Timestamp::now()).id;
            let news = runs.news(id);
            // Only so many records are kept.
            let from = runs.runs.len().saturating_sub(3);
            runs.runs.drain(..from);
            news
        };
        assert_eq!(end(Succeeded), None);
        assert_eq!(end(Failed), Some(News::Fails(Failed)));
        for outcome in [TimedOut, Failed, Skipped, Failed, Failed, Stopped] {
            assert_eq!(end(outcome), None);
        }
        assert_eq!(end(Succeeded), Some(News::Works));
        assert_eq!(end(Succeeded), None);
        assert_eq!(end(Interrupted), Some(News::Fails(Interrupted)));
        // The message did not get through.
        runs.runs.last_mut().unwrap().told = false;
        let id = runs.add(Failed, None, Timestamp::now()).id;
        assert_eq!(runs.news(id), Some(News::Fails(Failed)));
    }

    #[test]
    fn a_damaged_list_is_named_and_a_new_one_uses_no_old_number() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(&temp.path().canonicalize().unwrap());
        let dir = store.lock("n").unwrap();
        dir.write(&RUNS, b"{\"last\": 1").unwrap();
        let _session = store.hold("n", 7).unwrap();
        let error = store.runs("n").unwrap_err();
        assert!(
            error.contains("automations/n/runs.json is damaged"),
            "{error}"
        );
        fs::remove_file(store.folder("n").join(RUNS.name)).unwrap();
        let mut runs = dir.runs(&store).unwrap();
        assert_eq!(runs.add(Outcome::Starting, None, Timestamp::now()).id, 8);
    }

    #[test]
    fn a_run_nobody_holds_is_interrupted_and_old_runs_go_with_their_output() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(&temp.path().canonicalize().unwrap());
        let now = Timestamp::now();
        let dir = store.lock("n").unwrap();
        let mut runs = Runs::default();
        runs.add(Outcome::Running, None, now);
        runs.add(Outcome::Running, None, now);
        dir.save(&store, &mut runs).unwrap();
        let hold = store.hold("n", 1).unwrap();
        let outcomes = || -> Vec<_> {
            let runs = store.runs("n").unwrap();
            runs.iter().map(|r| r.outcome).collect()
        };
        assert_eq!(outcomes(), [Outcome::Running, Outcome::Interrupted]);
        // Between the launch and the session's own hold.
        let second = runs.get(2).unwrap();
        second.outcome = Outcome::Starting;
        second.launched = Some(Timestamp::now().as_second());
        dir.save(&store, &mut runs).unwrap();
        assert_eq!(outcomes()[1], Outcome::Starting);

        fs::write(store.run_file("n", 2, "log"), "x").unwrap();
        for _ in 0..60 {
            runs.add(Outcome::Skipped, None, now);
            runs.add(Outcome::Succeeded, None, now);
        }
        runs.get(2).unwrap().finish(Outcome::Failed, "");
        dir.save(&store, &mut runs).unwrap();
        let kept = store.runs("n").unwrap();
        let count = |o| kept.iter().filter(|r| r.outcome == o).count();
        assert_eq!(
            (count(Outcome::Succeeded), count(Outcome::Skipped)),
            (50, 20)
        );
        // The first is still held, and numbers never come back.
        assert_eq!((kept[0].id, kept.last().unwrap().id), (1, 122));
        assert!(!store.run_file("n", 2, "log").exists());
        drop((hold, dir));
        assert_eq!(outcomes()[0], Outcome::Interrupted);
        assert_eq!(store.settle("n").unwrap(), [1]);
        assert_eq!(store.settle("n").unwrap(), [0; 0]);
        store
            .update("n", 1, |r| r.finish(Outcome::Stopped, ""))
            .unwrap();
        store
            .update("gone", 1, |_| panic!("no such automation"))
            .unwrap();
        assert!(!store.folder("gone").exists());
    }
}
