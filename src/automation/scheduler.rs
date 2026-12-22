//! Start what is due. Any number of schedulers may do this at once: a time is
//! marked as handled under the lock of its automation, before the run starts.
use super::{SERVICE, push, runner::Claim, runs::Outcome, schedule, store::Store};
use crate::{project_settings::Stores, service::Service, state_file::Directory};
use jiff::Timestamp;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{
    fs::{File, TryLockError},
    path::PathBuf,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

/// A pass comes once a minute, so a run is never quite on time.
const PUNCTUAL: i64 = 120;

fn lock_file(store: &Store) -> PathBuf {
    store.state().join("automations/serve.lock")
}

/// Whether `slc auto serve` is running.
pub fn serving(store: &Store) -> bool {
    let file = File::open(lock_file(store));
    file.is_ok_and(|f| matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// Whether something starts the automations on this computer.
pub fn on(store: &Store) -> bool {
    serving(store) || Service::user(&SERVICE).is_ok_and(|s| s.installed())
}

impl Claim {
    /// Claim the run that is due at `now`, if any, and write down the times
    /// that pass without one.
    pub fn scheduled(store: &Store, name: &str, now: Timestamp) -> Result<Option<Self>, String> {
        // Most passes find nothing to do, and need no lock.
        let ready = |d: &super::Definition| {
            let marks = store.marks(d, now);
            let due = marks.due(d, now);
            (marks, due)
        };
        let d = store.load(name)?;
        let (marks, due) = ready(&d);
        if due.is_none() && store.marked(name).as_ref() == Some(&marks) {
            return Ok(None);
        }
        let dir = store.lock(name)?;
        // Another command may have changed it, or removed it, until here.
        let d = store.load(name)?;
        let (mut marks, due) = ready(&d);
        let Some(due) = due else {
            dir.mark(&marks)?;
            return Ok(None);
        };
        let mut runs = dir.runs(store)?;
        marks.done = due.as_second();
        // The clock was set back, or the last pass ended before its mark.
        if runs.runs.iter().any(|r| r.due == Some(marks.done)) {
            dir.mark(&marks)?;
            return Ok(None);
        }
        let late = now.as_second() - due.as_second();
        if late > (d.late * 60).max(PUNCTUAL) {
            let run = runs.add(Outcome::Missed, Some(due), now);
            run.note = format!("Was due {}", schedule::show(due));
            dir.save(store, &mut runs)?;
            dir.mark(&marks)?;
            return Ok(None);
        }
        if let Some(reason) = d.full(&runs.runs) {
            let run = runs.add(Outcome::Skipped, Some(due), now);
            run.note = reason;
            dir.save(store, &mut runs)?;
            dir.mark(&marks)?;
            return Ok(None);
        }
        let id = runs.add(Outcome::Starting, Some(due), now).id;
        let hold = store.hold(name, id)?;
        // The record first: after a crash in between it says that the run was
        // interrupted, and keeps its time from starting again.
        dir.save(store, &mut runs)?;
        dir.mark(&marks)?;
        Ok(Some(Self::new(store, d, id, hold)))
    }
}

/// Runs whose session or computer went away. Their own process could not tell.
fn lost(store: &Store) -> Vec<(String, u64)> {
    let mut lost = vec![];
    for name in store.names().unwrap_or_default() {
        let ids = store.settle(&name).unwrap_or_default();
        lost.extend(ids.into_iter().map(|id| (name.clone(), id)));
    }
    lost
}

/// Claim everything that is due. One automation that cannot be read does not
/// keep the others from running.
fn pass(store: &Store, now: Timestamp) -> (Vec<Claim>, Vec<String>) {
    let mut claims = vec![];
    let mut problems = vec![];
    let names = store.names().unwrap_or_else(|e| {
        problems.push(e);
        vec![]
    });
    for name in names {
        match Claim::scheduled(store, &name, now) {
            Ok(claim) => claims.extend(claim),
            // Removed since the names were read.
            Err(_) if !store.path(&name).exists() => {}
            Err(e) => problems.push(e),
        }
    }
    (claims, problems)
}

enum Event {
    Finished,
    Stop,
}

/// Reports the end of a thread also when it panics. A tick that waited for it
/// forever would keep the timer from calling again.
struct Report(mpsc::Sender<Event>);

impl Drop for Report {
    fn drop(&mut self) {
        let _ = self.0.send(Event::Finished);
    }
}

/// To the start of the next minute, for a schedule in minutes.
fn rest(now: Timestamp) -> Duration {
    let into = now.as_millisecond().rem_euclid(60_000);
    Duration::from_millis(60_000 - into as u64)
}

/// Pass once a minute, `forever` or while starts are under way: a check or a
/// large worktree can take a while, and other automations are due meanwhile.
/// Starts under way are finished before this returns.
fn work(store: &Store, forever: bool, events: (mpsc::Sender<Event>, mpsc::Receiver<Event>)) {
    let (tx, rx) = events;
    let mut pending = 0;
    let mut stopping = false;
    let mut told: Vec<String> = vec![];
    loop {
        if !stopping {
            let lost = lost(store);
            if !lost.is_empty() {
                pending += 1;
                let report = Report(tx.clone());
                let store = store.clone();
                thread::spawn(move || {
                    let _report = report;
                    for (name, id) in lost {
                        push::tell(&store, &name, id);
                    }
                });
            }
            let (claims, problems) = pass(store, Timestamp::now());
            for problem in problems.iter().filter(|p| !told.contains(p)) {
                eprintln!("slc: {problem}");
            }
            told = problems;
            for claim in claims {
                pending += 1;
                let report = Report(tx.clone());
                thread::spawn(move || {
                    let _report = report;
                    let what = format!("run {} of {}", claim.id, claim.name());
                    match claim.start(&Stores::user()) {
                        Ok(Some(session)) => println!("Started {what} in session #{session}"),
                        Ok(None) => {}
                        Err(e) => eprintln!("slc: {what} failed. {e}"),
                    }
                });
            }
        }
        let wake = Timestamp::now() + rest(Timestamp::now());
        loop {
            if pending == 0 && (stopping || !forever) {
                return;
            }
            // The clock can jump, so it is read again.
            let left = wake.as_millisecond() - Timestamp::now().as_millisecond();
            let left = Duration::from_millis(left.clamp(0, 60_000) as u64);
            match rx.recv_timeout(left) {
                Ok(Event::Finished) => pending -= 1,
                Ok(Event::Stop) => stopping = true,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}

/// What the timer calls.
pub fn tick(store: &Store) {
    work(store, false, mpsc::channel());
}

/// Stay in the foreground until a signal.
pub fn serve(store: &Store) -> Result<(), String> {
    let path = lock_file(store);
    let folder = store.state().join("automations");
    let error = |e: std::io::Error| format!("{} · {e}", path.display());
    Directory::private(&folder).map_err(error)?;
    let file = super::runs::open(&path, true).map_err(error)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err("slc auto serve is already running".into()),
        Err(TryLockError::Error(e)) => return Err(error(e)),
    }
    let events = mpsc::channel();
    let mut signals = Signals::new([SIGHUP, SIGINT, SIGTERM]).map_err(error)?;
    let tx = events.0.clone();
    thread::spawn(move || {
        for _ in signals.forever() {
            if tx.send(Event::Stop).is_err() {
                break;
            }
        }
    });
    println!("Starting automations that are due. Runs go on after Ctrl+C");
    work(store, true, events);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{definition::Changes, schedule::second, store::Marks};

    struct Clock {
        store: Store,
        start: i64,
        _temp: tempfile::TempDir,
    }

    impl Clock {
        /// `n` runs every 30 minutes since minute 0.
        fn new(more: Changes) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::at(&temp.path().canonicalize().unwrap());
            let mut changes: Changes = vec![
                ("folder", Some("/w".into())),
                ("agent", Some("claude".into())),
                ("every", Some("30m".into())),
            ];
            changes.extend(more);
            let d = store.create("n", changes, &|_| Ok(())).unwrap();
            let start = Timestamp::now().as_second();
            store.restart(&d, second(start)).unwrap();
            Self {
                store,
                start,
                _temp: temp,
            }
        }

        fn at(&self, minute: i64) -> Timestamp {
            second(self.start + minute * 60)
        }

        fn pass(&self, minute: i64) -> Vec<Claim> {
            let (claims, problems) = pass(&self.store, self.at(minute));
            assert_eq!(problems, [""; 0]);
            claims
        }

        fn outcomes(&self) -> Vec<Outcome> {
            let runs = self.store.runs("n").unwrap();
            runs.iter().map(|r| r.outcome).collect()
        }

        fn end(&self, claims: Vec<Claim>) {
            for claim in claims {
                let end = |r: &mut super::super::runs::Run| r.finish(Outcome::Succeeded, "");
                self.store.update("n", claim.id, end).unwrap();
            }
        }
    }

    #[test]
    fn a_time_starts_one_run_and_a_long_sleep_does_not_make_up_for_all() {
        let clock = Clock::new(vec![]);
        assert!(clock.pass(0).is_empty() && clock.pass(29).is_empty());
        let claims = clock.pass(30);
        assert_eq!(claims.len(), 1);
        assert_eq!(clock.pass(30).len(), 0);
        clock.end(claims);
        assert!(clock.pass(31).is_empty());
        // Three times passed, and the last is ten minutes ago.
        let claims = clock.pass(130);
        assert_eq!(claims.len(), 1);
        let run = clock.store.runs("n").unwrap().pop().unwrap();
        assert_eq!(run.due, Some(clock.at(120).as_second()));
        clock.end(claims);
        assert!(clock.pass(149).is_empty());
        // Turned off and on again, the time in between is not made up.
        clock.store.switch("n", false, clock.at(150)).unwrap();
        assert!(clock.pass(200).is_empty());
        clock.store.switch("n", true, clock.at(205)).unwrap();
        assert!(clock.pass(206).is_empty());
        assert_eq!(clock.pass(235).len(), 1);
    }

    #[test]
    fn a_run_that_is_too_late_is_recorded_as_missed_once() {
        let clock = Clock::new(vec![("late", Some("5m".into()))]);
        assert!(clock.pass(100).is_empty() && clock.pass(101).is_empty());
        assert_eq!(clock.outcomes(), [Outcome::Missed]);
        let claims = clock.pass(125);
        assert_eq!(claims.len(), 1);
        clock.end(claims);
        assert_eq!(clock.outcomes(), [Outcome::Missed, Outcome::Succeeded]);
    }

    #[test]
    fn a_run_that_is_still_going_is_skipped_unless_told_otherwise() {
        let clock = Clock::new(vec![]);
        let first = clock.pass(30);
        assert!(clock.pass(60).is_empty());
        assert_eq!(clock.outcomes(), [Outcome::Starting, Outcome::Skipped]);
        // One whose process is gone does not count.
        drop(first);
        assert_eq!(clock.pass(90).len(), 1);

        let clock = Clock::new(vec![("overlap", Some("parallel".into()))]);
        let mut claims = vec![];
        for round in 1..=4 {
            claims.extend(clock.pass(30 * round));
        }
        assert_eq!(claims.len(), 4);
        assert!(clock.pass(150).is_empty());
        let run = clock.store.runs("n").unwrap().pop().unwrap();
        assert_eq!(run.outcome, Outcome::Skipped);
        assert!(run.note.contains("max_parallel is 4"), "{}", run.note);
        let d = clock.store.load("n").unwrap();
        let refused = Claim::by_hand(&clock.store, &d, clock.at(151));
        assert!(refused.err().unwrap().contains("max_parallel"));
        // One that ends makes room.
        clock.end(vec![claims.pop().unwrap()]);
        assert_eq!(clock.pass(180).len(), 1);
    }

    #[test]
    fn schedulers_at_the_same_moment_start_a_run_once() {
        let clock = Clock::new(vec![("overlap", Some("parallel".into()))]);
        for round in 1..=10 {
            let at = clock.at(30 * round);
            let claims: Vec<_> = thread::scope(|scope| {
                let passes: Vec<_> = (0..4)
                    .map(|_| scope.spawn(|| pass(&clock.store, at)))
                    .collect();
                passes
                    .into_iter()
                    .flat_map(|p| p.join().unwrap().0)
                    .collect()
            });
            assert_eq!(claims.len(), 1);
        }
        let last = clock.store.runs("n").unwrap().pop().unwrap();
        assert_eq!(last.id, 10);
    }

    /// `n` is due once, at `minute`, on the clock of `zone`.
    fn once(clock: &Clock, minute: i64, zone: &str) -> Changes {
        let tz = jiff::tz::TimeZone::get(zone).unwrap();
        let text = tz.to_datetime(clock.at(minute)).strftime("%Y-%m-%d %H:%M");
        vec![
            ("every", None),
            ("at", Some(text.to_string().into())),
            ("timezone", Some(zone.into())),
        ]
    }

    #[test]
    fn a_clock_that_is_set_back_does_not_start_a_time_again() {
        let clock = Clock::new(vec![]);
        let claims = clock.pass(30);
        assert_eq!(claims.len(), 1);
        clock.end(claims);
        // Ten minutes back, and the same half hour comes again.
        assert!(clock.pass(20).is_empty());
        assert!(clock.pass(30).is_empty() && clock.pass(31).is_empty());
        let claims = clock.pass(60);
        assert_eq!(claims.len(), 1);
        clock.end(claims);
        assert_eq!(clock.outcomes(), [Outcome::Succeeded; 2]);
    }

    #[test]
    fn a_single_time_is_over_once_it_ran_also_in_another_time_zone() {
        let clock = Clock::new(vec![]);
        let change = |changes| clock.store.change("n", changes, &|_| Ok(())).unwrap();
        let d = change(once(&clock, 30, "Asia/Seoul"));
        clock.store.restart(&d, clock.at(0)).unwrap();
        let claims = clock.pass(31);
        assert_eq!(claims.len(), 1);
        clock.end(claims);
        // The computer moves west, where the same time is still to come.
        let marks = clock.store.marked("n").unwrap();
        let mut west = d.clone();
        let zone = Some("Europe/Berlin".into());
        west.schedule = schedule::Schedule::new(d.schedule.rule.clone(), zone).unwrap();
        let later = clock.at(24 * 60);
        assert!(
            west.schedule
                .last(second(marks.done), later, marks.since())
                .is_some()
        );
        assert_eq!(marks.due(&west, later), None);
        assert_eq!(clock.store.next(&d, clock.at(32)), None);
    }

    #[test]
    fn a_crash_between_the_record_and_the_mark_starts_nothing_again() {
        let clock = Clock::new(vec![]);
        let before = clock.store.lock("n").unwrap();
        let marks = clock.store.marked("n").unwrap();
        drop(before);
        drop(clock.pass(30));
        // As if the mark had not been written.
        clock.store.lock("n").unwrap().mark(&marks).unwrap();
        assert!(clock.pass(31).is_empty());
        assert_eq!(clock.outcomes(), [Outcome::Interrupted]);
    }

    #[test]
    fn a_file_that_gets_a_new_name_does_not_repeat_an_old_time() {
        let clock = Clock::new(vec![]);
        let (from, to) = (clock.store.path("n"), clock.store.path("m"));
        let old = std::time::SystemTime::now() - Duration::from_secs(40 * 60);
        let file = File::options().write(true).open(&from).unwrap();
        file.set_modified(old).unwrap();
        std::fs::rename(from, to).unwrap();
        let (claims, problems) = pass(&clock.store, clock.at(1));
        assert_eq!((claims.len(), problems.len()), (0, 0));
    }

    #[test]
    fn a_broken_file_is_named_and_the_others_run() {
        let clock = Clock::new(vec![]);
        std::fs::write(clock.store.path("broken"), "x").unwrap();
        let (claims, problems) = pass(&clock.store, clock.at(30));
        assert_eq!((claims.len(), problems.len()), (1, 1));
        assert!(problems[0].contains("broken.toml"));
        // A definition changed by hand gets marks that stay.
        let marks: Option<Marks> = clock.store.marked("n");
        assert_eq!(marks.unwrap().done, clock.at(30).as_second());
    }

    #[test]
    fn a_pass_comes_at_the_start_of_each_minute() {
        assert_eq!(rest(second(120)), Duration::from_secs(60));
        assert_eq!(rest(second(121)), Duration::from_secs(59));
    }
}
