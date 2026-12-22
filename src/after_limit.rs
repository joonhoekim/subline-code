//! Going on by itself after a usage limit. The user turns it on for one
//! session. A helper then reads the record of that session. When the last turn
//! ended at a limit, it waits for the reset that the record names, types one
//! fixed line once, and is done with the session. It gives up when the session
//! does not take the line soon enough.
use crate::{
    ports::Process,
    sessions::{self, clean},
    state_file::{Directory, StateFile},
    tasks::{into, place, wake::detach},
    transcript::{Kind, last},
    typing::{Typed, Who},
    ui::usage::local_time,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{File, TryLockError},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};
use subline_core::Place;
use subline_terminal_proto::{self as wire, SessionInfo, activity};

/// What is typed. No letter or digit alone may answer a menu.
pub const LINE: &str = "The usage limit has reset. Continue where you stopped.";
/// The service may be a little later than the time it named.
const GRACE: u64 = 60;
/// Claude Code can go on by itself, some time after the reset. A line of ours
/// that came first would make it do the work twice.
const GRACE_CLAUDE: u64 = 5 * 60;
/// Counted from the reset. A line that comes much later surprises.
pub const GIVE_UP: u64 = 30 * 60;
const TICK: Duration = Duration::from_secs(3);
/// The longest time between two looks while nothing changes.
const REST: Duration = Duration::from_secs(24);

const FILE: StateFile = StateFile {
    name: "sessions.json",
    label: "Continue",
    limit: 256 * 1024,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// On, and no limit was reached.
    On,
    /// At a limit that resets at this time, in seconds.
    Waiting(u64),
    Sent(u64),
    GaveUp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub session: u64,
    pub process: String,
    pub name: String,
    daemon: PathBuf,
    program: String,
    /// It works on a task, below the supervisor of its run.
    #[serde(default)]
    worker: bool,
    pub state: State,
    /// Why the line did not go in yet.
    pub note: Option<String>,
}

impl Entry {
    /// Whether a line may still follow.
    pub fn active(&self) -> bool {
        matches!(self.state, State::On | State::Waiting(_))
    }

    /// Whether it is of the daemon that commands here talk to.
    pub fn here(&self) -> bool {
        let daemon = std::path::absolute(wire::paths::local_socket_path());
        daemon.is_ok_and(|daemon| daemon == self.daemon)
    }

    fn who(&self) -> Who<'_> {
        match self.worker {
            true => Who::Worker(&self.program),
            false => Who::Lead(&self.program),
        }
    }

    fn place(&self) -> Place {
        use std::os::unix::ffi::OsStrExt;
        Place {
            daemon: self.daemon.as_os_str().as_bytes().to_vec(),
            session: self.session,
            process: self.process.clone(),
        }
    }

    pub fn words(&self) -> String {
        match (&self.state, &self.note) {
            (State::On, _) => "on, no limit was reached".into(),
            (State::Waiting(at), None) => format!("continues {}", clock(*at)),
            (State::Waiting(at), Some(note)) => format!("continues {} · {note}", clock(*at)),
            (State::Sent(at), _) => format!("continued {}", clock(*at)),
            (State::GaveUp, note) => format!(
                "gave up{}",
                note.as_ref().map(|n| format!(" · {n}")).unwrap_or_default()
            ),
        }
    }
}

/// A time of today, or with its day.
pub fn clock(seconds: u64) -> String {
    let day = |at: &str| at.split(' ').next().map(str::to_owned);
    let Some(at) = local_time(seconds) else {
        return "?".into();
    };
    match at.split_once(' ') {
        Some((_, time)) if local_time(now()).and_then(|t| day(&t)) == day(&at) => time.into(),
        _ => at,
    }
}

fn now() -> u64 {
    crate::tasks::observe::now_ms() / 1000
}

/// The sessions it is on for, kept in a private folder.
#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn at(state: &Path) -> Self {
        Self(state.join("after-limit"))
    }

    pub fn user() -> Result<Self, String> {
        let dir = crate::tasks::state_dir().map_err(|e| e.to_string())?;
        Ok(Self::at(&dir))
    }

    pub fn list(&self) -> Result<Vec<Entry>, String> {
        let bytes = FILE.read(&self.0).map_err(|e| e.to_string())?;
        bytes.map_or(Ok(vec![]), |b| {
            serde_json::from_slice(&b).map_err(|_| "Unreadable list of sessions".into())
        })
    }

    fn edit<T>(&self, change: impl FnOnce(&mut Vec<Entry>) -> T) -> Result<T, String> {
        let failed = |e: io::Error| e.to_string();
        let dir = Directory::private(&self.0)
            .and_then(Directory::lock)
            .map_err(failed)?;
        let old = self.list()?;
        let mut new = old.clone();
        let result = change(&mut new);
        if new != old {
            let bytes = serde_json::to_vec(&new).map_err(|e| e.to_string())?;
            FILE.write(&dir, &bytes).map_err(failed)?;
        }
        Ok(result)
    }

    /// Change the entry of one process. None when it is off by now.
    fn set(&self, process: &str, change: impl FnOnce(&mut Entry)) -> Result<Option<()>, String> {
        self.edit(|all| all.iter_mut().find(|e| e.process == process).map(change))
    }

    /// Whether the entry still has its work, which only a worker can lose.
    fn assigned(&self, entry: &Entry) -> anyhow::Result<bool> {
        let state = self.0.parent().filter(|_| entry.worker);
        state.map_or(Ok(true), |state| {
            Ok(place::worker_program(state, &entry.place())?.is_some())
        })
    }

    pub fn off(&self, process: &str) -> Result<bool, String> {
        self.edit(|all| {
            let before = all.len();
            all.retain(|e| e.process != process);
            all.len() < before
        })
    }

    /// Turn it on for the session `chosen` accepts.
    pub fn on(&self, chosen: impl Fn(&SessionInfo) -> bool) -> Result<Entry, String> {
        if wire::remote::host().is_some() {
            return Err("The session is on another machine. Turn it on there".into());
        }
        let daemon = std::path::absolute(wire::paths::local_socket_path());
        let daemon = daemon.map_err(|e| e.to_string())?;
        let mut stream = sessions::connect().map_err(|e| e.to_string())?;
        let list = sessions::list(&mut stream).map_err(|e| e.to_string())?;
        let live = |s: &&SessionInfo| s.ended.is_none() && chosen(s);
        let s = list.iter().find(live).ok_or("No such session")?;
        let end = s.agents.first().and_then(record);
        let end = end
            .ok_or("Only a session of Claude Code or Codex with its hook tells about its limits")?;
        let end = last::read(&end.0, end.1, None).map_err(|e| e.to_string())?;
        let resets = end.and_then(|(_, end)| end.resets);
        if resets.is_some_and(|at| now() > at + GIVE_UP) {
            return Err("Its limit has reset long ago. Continue it yourself".into());
        }
        let mut entry = Entry {
            session: s.id.0,
            process: s
                .pid
                .and_then(process)
                .ok_or("Its process cannot be read")?,
            name: sessions::display_name(s),
            daemon,
            program: String::new(),
            worker: false,
            state: resets.map_or(State::On, State::Waiting),
            note: None,
        };
        let front = s.program.clone().filter(|p| activity::agent(p));
        let state = self.0.parent();
        let worker = || place::worker_program(state?, &entry.place()).ok()?;
        let found = match front {
            Some(program) => (program, false),
            None => worker()
                .map(|program| (program, true))
                .ok_or("The agent is not in front in its session")?,
        };
        (entry.program, entry.worker) = found;
        self.edit(|all| {
            // Room for the ones that count.
            all.retain(|e| e.process != entry.process && Process::runs(&e.process) != Some(false));
            all.push(entry.clone());
        })?;
        self.ensure().map_err(|e| e.to_string())?;
        Ok(entry)
    }

    /// The helper holds this lock. None while it runs.
    fn lock(&self) -> io::Result<Option<File>> {
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(self.0.join("helper.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Start the helper unless it runs or has nothing to do.
    pub fn ensure(&self) -> io::Result<()> {
        let needed = self.list().is_ok_and(|all| all.iter().any(Entry::active));
        if !needed || self.lock()?.is_none() {
            return Ok(());
        }
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("__after_limit")
            .arg(&self.0)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut command);
        command.spawn()?.wait()?;
        Ok(())
    }
}

fn process(pid: u32) -> Option<String> {
    Process::read(pid)?.identity()
}

fn record(agent: &wire::Agent) -> Option<(PathBuf, Kind)> {
    crate::workspace::Record {
        session: String::new(),
        transcript: agent.transcript.clone(),
        resume: agent.resume.clone(),
        cwd: None,
        at: 0,
    }
    .readable()
    .filter(|(_, kind)| last::tells(*kind))
}

/// What to do about a session at `now`, by the end of its record.
#[derive(Debug, PartialEq)]
enum Next {
    Be(State),
    Type(u64),
}

fn next(resets: Option<u64>, kind: Kind, now: u64) -> Next {
    let grace = match kind {
        Kind::Claude => GRACE_CLAUDE,
        _ => GRACE,
    };
    match resets {
        None => Next::Be(State::On),
        Some(at) if now < at + grace => Next::Be(State::Waiting(at)),
        Some(at) if now <= at + GIVE_UP => Next::Type(at),
        Some(_) => Next::Be(State::GaveUp),
    }
}

/// What the helper remembers of a session between two looks.
#[derive(Default)]
struct Seen {
    record: Option<(PathBuf, last::Stamp)>,
    resets: Option<u64>,
    /// The rest in which the line did not go through. Another would not either.
    deaf: Option<u64>,
}

/// The helper itself, until no session needs it.
pub fn serve(dir: &Path) -> Result<(), String> {
    let store = Store(dir.to_owned());
    let mut seen: HashMap<String, Seen> = HashMap::new();
    loop {
        // One that ends holds the lock for a moment more.
        let mut held = None;
        for _ in 0..20 {
            held = store.lock().map_err(|e| e.to_string())?;
            if held.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        if held.is_none() {
            return Ok(());
        }
        let (mut before, mut pause) = (vec![], TICK);
        loop {
            let entries: Vec<_> = store.list()?.into_iter().filter(Entry::active).collect();
            if entries.is_empty() {
                break;
            }
            for entry in &entries {
                let seen = seen.entry(entry.process.clone()).or_default();
                step(&store, entry, seen)?;
            }
            pause = pause_after(pause, entries == before, &entries, now());
            before = entries;
            thread::sleep(pause);
        }
        drop(held);
        // A session that came while the lock was still taken found a helper.
        if !store.list()?.iter().any(Entry::active) {
            return Ok(());
        }
    }
}

/// Rarer looks while nothing changes, except once a line may go in: then the
/// agent can come to rest at any moment.
fn pause_after(last: Duration, same: bool, entries: &[Entry], now: u64) -> Duration {
    let due = |e: &Entry| matches!(e.state, State::Waiting(at) if now >= at);
    match same && !entries.iter().any(due) {
        true => (last * 2).min(REST),
        false => TICK,
    }
}

fn step(store: &Store, entry: &Entry, seen: &mut Seen) -> Result<(), String> {
    if Process::runs(&entry.process) == Some(false) {
        return store.off(&entry.process).map(drop);
    }
    // A daemon that restarts is back in a moment.
    let place = entry.place();
    let Ok(mut stream) = place::connect(&place.daemon) else {
        return Ok(());
    };
    let Ok(list) = sessions::list(&mut stream) else {
        return Ok(());
    };
    let Some(info) = place::session(&list, &place) else {
        return Ok(());
    };
    match store.assigned(entry) {
        Ok(true) => {}
        // Its agent can go on after the task was taken from it.
        Ok(false) => return store.off(&entry.process).map(drop),
        // The store is busy for a moment.
        Err(_) => return Ok(()),
    }
    let Some((path, kind)) = info.agents.first().and_then(record) else {
        return Ok(());
    };
    let known = seen
        .record
        .as_ref()
        .filter(|(p, _)| *p == path)
        .map(|(_, stamp)| *stamp);
    match last::read(&path, kind, known) {
        Ok(Some((stamp, end))) => {
            seen.resets = end.resets;
            seen.record = Some((path.clone(), stamp));
        }
        Ok(None) => {}
        Err(_) => return Ok(()),
    }
    let at = match next(seen.resets, kind, now()) {
        Next::Type(at) => at,
        Next::Be(state) => {
            if state != entry.state {
                let gave_up = state == State::GaveUp;
                store.set(&entry.process, |e| {
                    e.state = state;
                    if !gave_up {
                        e.note = None;
                    }
                })?;
            }
            return Ok(());
        }
    };
    let rest = info.told.as_ref().map(|told| told.changed_ms);
    if rest.is_some() && rest == seen.deaf {
        return Ok(());
    }
    let mut claimed = false;
    let typed = into::offer(&place, entry.who(), LINE, || {
        // The user may have gone on or turned it off until here.
        let end = last::read(&path, kind, None)?;
        if end.and_then(|(_, end)| end.resets) != Some(at) || !store.assigned(entry)? {
            return Ok(false);
        }
        let set = store.set(&entry.process, |e| {
            // Before the first key, so that a crash cannot lead to a second line.
            claimed = e.active();
            if claimed {
                (e.state, e.note) = (State::Sent(now()), None);
            }
        });
        set.map_err(anyhow::Error::msg)?;
        Ok(claimed)
    });
    let why = match typed {
        Ok(Typed::Sent) => return Ok(()),
        Ok(Typed::Refused(why)) => why,
        Ok(Typed::Unsent(why)) => {
            seen.deaf = rest;
            why
        }
        // Lost on the way. Whether the line arrived is unknown, so it stays sent.
        Err(e) => {
            let note = clean(&format!("{e:#}"));
            return store.set(&entry.process, |e| e.note = Some(note)).map(drop);
        }
    };
    let note = Some(why.text().to_owned());
    if claimed || entry.note != note || entry.state != State::Waiting(at) {
        store.set(&entry.process, |e| {
            (e.state, e.note) = (State::Waiting(at), note);
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_goes_in_only_between_the_reset_and_the_end_of_the_wait() {
        let be = |state| Next::Be(state);
        let after = |resets, now| next(resets, Kind::Codex, now);
        let claude = next(Some(1000), Kind::Claude, 1000 + GRACE);
        assert_eq!(claude, be(State::Waiting(1000)));
        assert_eq!(after(None, 5000), be(State::On));
        assert_eq!(after(Some(1000), 900), be(State::Waiting(1000)));
        assert_eq!(
            after(Some(1000), 1000 + GRACE - 1),
            be(State::Waiting(1000))
        );
        assert_eq!(after(Some(1000), 1000 + GRACE), Next::Type(1000));
        assert_eq!(after(Some(1000), 1000 + GIVE_UP), Next::Type(1000));
        assert_eq!(after(Some(1000), 1001 + GIVE_UP), be(State::GaveUp));
    }

    fn entry() -> Entry {
        Entry {
            session: 3,
            process: "1:x:2".into(),
            name: "a".into(),
            daemon: "/d".into(),
            program: "claude".into(),
            worker: false,
            state: State::Waiting(7),
            note: None,
        }
    }

    #[test]
    fn the_helper_looks_less_often_while_nothing_changes() {
        let pause = |last, same, now| pause_after(last, same, &[entry()], now);
        assert_eq!(pause(TICK, true, 0), TICK * 2);
        assert_eq!(pause(REST, true, 0), REST);
        assert_eq!(pause(REST, false, 0), TICK);
        assert_eq!(pause(REST, true, 7), TICK, "the limit has reset");
    }

    #[test]
    fn a_change_for_a_session_that_was_turned_off_is_lost() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(&temp.path().canonicalize().unwrap());
        let entry = entry();
        assert!(store.list().unwrap().is_empty());
        store.edit(|all| all.push(entry.clone())).unwrap();
        assert_eq!(store.list().unwrap(), [entry]);
        assert!(store.off("1:x:2").unwrap());
        assert!(!store.off("1:x:2").unwrap());
        let set = store.set("1:x:2", |e| e.state = State::On).unwrap();
        assert!(set.is_none() && store.list().unwrap().is_empty());
    }
}
