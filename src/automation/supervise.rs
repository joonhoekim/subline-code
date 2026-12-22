//! The program of a run's session. It starts the automation's own program in
//! front, as a shell does, ends it at the limit and writes down the result.
use super::{
    push,
    runs::{Outcome, Run},
    store::{Store, failed},
};
use crate::{live::Live, service, sessions, state_file::StateFile};
use jiff::Timestamp;
use nix::libc;
use serde::{Deserialize, Serialize};
use signal_hook::{
    consts::{SIGHUP, SIGTERM},
    iterator::Signals,
};
use std::{
    env, io,
    io::Write,
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Command, ExitStatus},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::activity;
use subline_terminal_proto::{self as wire, Activity, SessionInfo};

/// How often an agent's own report is read.
const LOOK: Duration = Duration::from_secs(2);
/// From asking a program to end until it is killed.
const PATIENCE: Duration = Duration::from_secs(10);
const CLOSED: &str = "Its session was closed";
const LOG_ROWS: usize = 5000;
const LOG_LIMIT: usize = 1024 * 1024;

/// Set for the agent of a run and the commands it gives.
pub const BY_AGENT: &str = "SUBLINE_CODE_AUTOMATED_AGENT";

/// What to run. In a file, because an instruction can be long and private.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub command: Vec<String>,
    pub setup: Option<String>,
    /// The limit.
    pub seconds: u64,
    pub agent: bool,
}

fn file(name: &str) -> StateFile<'_> {
    StateFile {
        name,
        label: "Run",
        limit: 2 * 1024 * 1024,
    }
}

impl Work {
    pub fn save(&self, store: &Store, name: &str, id: u64) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        let dir = store.lock(name)?;
        dir.write(&file(&format!("run-{id}.json")), &bytes)
    }

    fn load(store: &Store, name: &str, id: u64) -> Result<Self, String> {
        let bytes = file(&format!("run-{id}.json")).read(&store.folder(name));
        let bytes = bytes.map_err(|e| failed(&store.folder(name), e))?;
        let bytes = bytes.ok_or("Nothing to run")?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    }
}

/// What a run printed: its session's screen while that is there, and what was
/// kept of it afterwards.
pub fn output(store: &Store, name: &str, run: &Run) -> Result<Option<String>, String> {
    if let Some(session) = store.session(name, run)
        && let Ok(text) = screen(session)
    {
        return Ok(Some(text));
    }
    log(store, name, run.id)
}

fn log(store: &Store, name: &str, id: u64) -> Result<Option<String>, String> {
    let bytes = file(&format!("run-{id}.log")).read(&store.folder(name));
    let bytes = bytes.map_err(|e| failed(&store.folder(name), e))?;
    Ok(bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
}

/// What a session shows and showed, without the blank end.
fn screen(session: u64) -> Result<String, String> {
    let history = Live::preview(session, 1, 0)?.history;
    let rows = (history + 1).min(LOG_ROWS) as u16;
    let mut lines = Live::preview(session, rows, 0)?.lines();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let mut text = lines.join("\n");
    if text.len() > LOG_LIMIT {
        let mut from = text.len() - LOG_LIMIT;
        while !text.is_char_boundary(from) {
            from += 1;
        }
        text.drain(..from);
    }
    Ok(text)
}

enum Event {
    Exit(io::Result<ExitStatus>),
    Signal(i32),
}

/// Give the terminal to a process group. Without a terminal nothing happens.
fn front(group: i32) {
    // SAFETY: both calls are async-signal-safe and change no memory. A
    // process in the background would be stopped by the second without the
    // first.
    unsafe {
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        libc::tcsetpgrp(0, group);
    }
}

fn spawn(mut command: Command, events: &mpsc::Sender<Event>) -> io::Result<i32> {
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setpgid(0, 0);
            front(libc::getpid());
            libc::signal(libc::SIGTTOU, libc::SIG_DFL);
            Ok(())
        });
    }
    let child = command.spawn()?;
    let pid = child.id() as i32;
    let events = events.clone();
    thread::spawn(move || {
        let mut status = 0;
        let result = loop {
            // SAFETY: waits for the child above, which nothing else reaps.
            let found = unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) };
            if found < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(error);
            }
            if libc::WIFSTOPPED(status) {
                // There is no shell here to bring it back after Ctrl+Z.
                front(pid);
                // SAFETY: the child is stopped, so it is still ours.
                unsafe { libc::killpg(pid, libc::SIGCONT) };
                continue;
            }
            break Ok(ExitStatus::from_raw(status));
        };
        front(std::process::id() as i32);
        let _ = events.send(Event::Exit(result));
    });
    Ok(pid)
}

fn signal(group: i32, signal: i32) {
    // SAFETY: the group belongs to the child this process started.
    unsafe { libc::killpg(group, signal) };
}

fn result(status: ExitStatus) -> (Outcome, String) {
    match (status.code(), status.signal()) {
        (Some(0), _) => (Outcome::Succeeded, String::new()),
        (Some(code), _) => (Outcome::Failed, format!("Ended with exit code {code}")),
        (_, Some(libc::SIGHUP)) => (Outcome::Stopped, CLOSED.into()),
        (_, Some(libc::SIGINT | libc::SIGTERM)) => (Outcome::Stopped, "Ended by a signal".into()),
        (_, other) => {
            let signal = other.unwrap_or_default();
            (Outcome::Failed, format!("Ended by signal {signal}"))
        }
    }
}

/// What the agent said about its turn. Silence is not an answer.
fn finished(session: &SessionInfo, worked: &mut bool) -> Option<(Outcome, String)> {
    match session.status.as_ref()?.state {
        Activity::Busy | Activity::Waiting => {
            *worked = true;
            None
        }
        Activity::Done => Some((Outcome::Succeeded, String::new())),
        // Someone looked at the finished session before this did.
        Activity::Idle => worked.then(|| (Outcome::Succeeded, String::new())),
        Activity::Error => Some((Outcome::Failed, "The agent stopped on an error".into())),
    }
}

struct Supervisor {
    store: Store,
    name: String,
    id: u64,
    session: Option<u64>,
    /// The result is written.
    done: bool,
    worked: bool,
    socket: Option<wire::Stream>,
    conversation: Option<String>,
}

impl Supervisor {
    fn update(&self, change: impl FnOnce(&mut Run)) {
        if let Err(e) = self.store.update(&self.name, self.id, change) {
            eprintln!("slc: {e}");
        }
    }

    fn finish(&mut self, outcome: Outcome, note: &str, code: Option<i32>) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        self.update(|r| {
            r.finish(outcome, note);
            r.code = code;
        });
        push::tell(&self.store, &self.name, self.id);
    }

    fn look(&mut self) -> Option<SessionInfo> {
        let session = self.session?;
        if self.socket.is_none() {
            self.socket = sessions::connect().ok();
        }
        match sessions::list(self.socket.as_mut()?) {
            Ok(list) => list.into_iter().find(|s| s.id.0 == session),
            Err(_) => {
                self.socket = None;
                None
            }
        }
    }

    /// Keep the output. `drained` first waits until the terminal has read all
    /// of it, which it has once it shows a title written after the output.
    fn log(&mut self, drained: bool) {
        let Some(session) = self.session else { return };
        if drained {
            let title = format!("{} · run {} ended", self.name, self.id);
            print!("\x1b]2;{title}\x07");
            let _ = io::stdout().flush();
            let end = Instant::now() + Duration::from_secs(2);
            while self.look().is_some_and(|s| s.title != title) && Instant::now() < end {
                thread::sleep(Duration::from_millis(20));
            }
        }
        let saved = screen(session).and_then(|text| {
            let dir = self.store.lock(&self.name)?;
            dir.write(&file(&format!("run-{}.log", self.id)), text.as_bytes())
        });
        if let Err(e) = saved {
            eprintln!("slc: Output not saved · {e}");
        }
    }

    /// Read what the agent says about itself.
    fn agent(&mut self) {
        let Some(info) = self.look() else { return };
        if let Some(agent) = info.agents.first()
            && agent.resume.is_some()
            && agent.resume != self.conversation
        {
            self.conversation.clone_from(&agent.resume);
            let resume = agent.resume.clone().unwrap_or_default();
            // `claude --resume ID` ends in the conversation's ID.
            let id = resume.split_whitespace().last().map(str::to_owned);
            self.update(|r| {
                r.conversation = id;
                r.resume = Some(resume);
            });
        }
        let mut worked = self.worked;
        if let Some((outcome, note)) = finished(&info, &mut worked) {
            self.log(false);
            self.finish(outcome, &note, None);
        }
        self.worked = worked;
    }

    /// Run one program to its end. None when the run is over with it.
    fn step(
        &mut self,
        command: Command,
        agent: bool,
        limit: Instant,
        events: &(mpsc::Sender<Event>, mpsc::Receiver<Event>),
    ) -> Option<ExitStatus> {
        let program = command.get_program().to_string_lossy().into_owned();
        let group = match spawn(command, &events.0) {
            Ok(group) => group,
            Err(e) => {
                let note = format!("Could not start {program} · {e}");
                eprintln!("slc: {note}");
                self.finish(Outcome::Failed, &note, None);
                return None;
            }
        };
        let mut kill: Option<Instant> = None;
        loop {
            let now = Instant::now();
            let mut wait = Duration::from_secs(3600);
            if let Some(at) = kill {
                wait = at.saturating_duration_since(now);
            } else if !self.done {
                wait = limit.saturating_duration_since(now);
                if agent {
                    wait = wait.min(LOOK);
                }
            }
            match events.1.recv_timeout(wait) {
                Ok(Event::Exit(status)) => {
                    let status = match status {
                        Ok(status) => status,
                        Err(e) => {
                            self.finish(Outcome::Failed, &format!("Lost {program} · {e}"), None);
                            return None;
                        }
                    };
                    // What it left behind goes with it.
                    signal(group, libc::SIGHUP);
                    return (!self.done).then_some(status);
                }
                Ok(Event::Signal(which)) => {
                    // The session is closing: there may be only a second.
                    let note = match which {
                        SIGHUP => CLOSED,
                        _ => "Ended on request",
                    };
                    if which == SIGTERM && !self.done {
                        self.log(false);
                    }
                    self.finish(Outcome::Stopped, note, None);
                    signal(group, which);
                    kill = kill.or(Some(Instant::now() + PATIENCE));
                }
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    if kill.is_some_and(|at| now >= at) {
                        signal(group, libc::SIGKILL);
                        kill = Some(now + PATIENCE);
                    } else if !self.done && now >= limit {
                        self.log(false);
                        let note = if agent && !self.worked {
                            "The agent never said what it was doing"
                        } else {
                            ""
                        };
                        self.finish(Outcome::TimedOut, note, None);
                        signal(group, libc::SIGTERM);
                        kill = Some(now + PATIENCE);
                    } else if agent && !self.done && kill.is_none() {
                        self.agent();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// A variable that belongs to this process or to what started it.
fn private(name: &str) -> bool {
    name.starts_with("SUBLINE_CODE_") && name != "SUBLINE_CODE_STATE_DIR"
        || service::VARS.contains(&name)
}

pub fn run(name: &str, id: u64) -> Result<(), String> {
    let store = Store::user()?;
    let _hold = store.hold(name, id)?;
    let events = mpsc::channel();
    let mut signals = Signals::new([SIGHUP, SIGTERM]).map_err(|e| e.to_string())?;
    let sender = events.0.clone();
    thread::spawn(move || {
        for signal in signals.forever() {
            if sender.send(Event::Signal(signal)).is_err() {
                break;
            }
        }
    });
    let work = Work::load(&store, name, id)?;
    let mut supervisor = Supervisor {
        store,
        name: name.to_owned(),
        id,
        session: wire::env::own_session().map(|id| id.0),
        done: false,
        worked: false,
        socket: None,
        conversation: None,
    };
    let session = supervisor.session;
    let mut wanted = false;
    supervisor.store.update(name, id, |r| {
        // Not again in a session that is started over, and not once the run
        // was stopped or given up.
        wanted = r.outcome == Outcome::Starting;
        if !wanted {
            return;
        }
        r.outcome = Outcome::Running;
        r.pid = Some(std::process::id());
        r.session = session;
        r.start = Timestamp::now().as_second();
    })?;
    if !wanted {
        return Err(format!("Run {id} of {name} is over"));
    }
    let limit = Instant::now() + Duration::from_secs(work.seconds);
    let command = |words: &[String]| {
        let mut command = Command::new(&words[0]);
        command.args(&words[1..]);
        for (key, _) in env::vars_os() {
            if key.to_str().is_some_and(private) {
                command.env_remove(key);
            }
        }
        command
    };
    if let Some(text) = &work.setup {
        let words = ["sh", "-ec", text].map(str::to_owned);
        let Some(status) = supervisor.step(command(&words), false, limit, &events) else {
            return Ok(());
        };
        if !status.success() {
            let (_, note) = result(status);
            supervisor.finish(Outcome::Failed, &format!("Setup: {note}"), status.code());
            supervisor.log(true);
            return Ok(());
        }
    }
    let mut main = command(&work.command);
    for name in ["SLC_MAIN_CHECKOUT", "SLC_WORKTREE", "SLC_BRANCH"] {
        main.env_remove(name);
    }
    // The session shows slc as its program, and not every agent has a hook.
    let program = work.command[0].rsplit('/').next().unwrap_or_default();
    if work.agent || activity::agent(program) {
        main.env(BY_AGENT, "1");
    }
    if let Some(status) = supervisor.step(main, work.agent, limit, &events) {
        // The result first: a session that is being closed has a second left.
        let (outcome, note) = result(status);
        supervisor.finish(outcome, &note, status.code());
        supervisor.log(true);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_names_how_a_program_ended() {
        let of = |raw| result(ExitStatus::from_raw(raw));
        assert_eq!(of(0).0, Outcome::Succeeded);
        assert_eq!(
            of(3 << 8),
            (Outcome::Failed, "Ended with exit code 3".into())
        );
        assert_eq!(of(libc::SIGINT).0, Outcome::Stopped);
        assert_eq!(of(libc::SIGSEGV).0, Outcome::Failed);
        assert!(private("SUBLINE_CODE_TICKET") && !private("SUBLINE_CODE_STATE_DIR"));
    }
}
