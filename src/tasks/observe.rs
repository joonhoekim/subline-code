//! What each worker's session shows right now. Nothing in slc runs all the time,
//! so this is read by the commands that need it.
use super::place;
use crate::ports::Process;
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};
use subline_core::Assigned;
use subline_terminal_proto::{
    Activity, SessionInfo, Stream, Teller,
    activity::{self, State},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Life {
    Alive,
    Ended,
    /// Too little evidence, for example a run from before processes were recorded.
    Unknown,
}

impl Life {
    pub fn word(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Ended => "ended",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Doing {
    Busy,
    /// Its session asks for a permission or an answer.
    Waiting,
    /// Its last turn ended on an error.
    Error,
    Idle,
    /// It reports nothing, and wrote nothing for a while.
    Quiet,
}

impl Doing {
    pub fn word(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Waiting => "waiting",
            Self::Error => "error",
            Self::Idle => "idle",
            Self::Quiet => "quiet",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Seen {
    pub life: Life,
    pub doing: Option<Doing>,
    /// When it began doing that, in milliseconds since the Unix epoch.
    pub since_ms: Option<u64>,
    pub output_ms: Option<u64>,
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The launcher reports the task number as the session's status. That says
/// nothing about what the worker does.
fn told_by_launcher(s: &SessionInfo) -> bool {
    s.told.is_some_and(|t| t.by == Teller::Command)
        && s.status.as_ref().is_some_and(|status| {
            status
                .note
                .strip_prefix('T')
                .and_then(|rest| rest.split(' ').next())
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// A worker's supervisor is the session's program, so the daemon cannot name the
/// agent below it. The recorded program stands in for it.
fn doing(s: &SessionInfo, program: &str, now: u64) -> (Doing, u64) {
    let mut s = s.clone();
    s.parent = None;
    if told_by_launcher(&s) {
        s.status = None;
        s.told = None;
    }
    if let Some(status) = &s.status {
        let state = match status.state {
            Activity::Busy => Doing::Busy,
            Activity::Waiting => Doing::Waiting,
            Activity::Error => Doing::Error,
            Activity::Done | Activity::Idle => Doing::Idle,
        };
        return (state, s.told.map_or(status.since_ms, |t| t.changed_ms));
    }
    s.program = Some(program.to_owned());
    let id = s.id;
    let (active, rang) = (s.active_ms, s.notified_ms);
    let shown = activity::project(std::slice::from_ref(&s), Some(now))[&id].own;
    match shown {
        Some(State::Waiting) => (Doing::Waiting, rang),
        _ if now.saturating_sub(active) < activity::BUSY_MS => (Doing::Busy, active),
        Some(State::Idle) => (Doing::Idle, active),
        _ => (Doing::Quiet, active),
    }
}

pub(super) struct Observer {
    /// One connection for each daemon, None when it does not answer.
    daemons: HashMap<Vec<u8>, Option<(Stream, Vec<SessionInfo>)>>,
    pub now: u64,
}

impl Observer {
    pub fn new() -> Self {
        Self {
            daemons: HashMap::new(),
            now: now_ms(),
        }
    }

    pub fn daemon(&mut self, daemon: &[u8]) -> Option<&mut (Stream, Vec<SessionInfo>)> {
        self.daemons
            .entry(daemon.to_owned())
            .or_insert_with(|| {
                let mut stream = place::connect(daemon).ok()?;
                let list = crate::sessions::list(&mut stream).ok()?;
                Some((stream, list))
            })
            .as_mut()
    }

    pub fn look(&mut self, run: &Assigned) -> Seen {
        let mut seen = Seen {
            life: Life::Unknown,
            doing: None,
            since_ms: None,
            output_ms: None,
        };
        let Some(place) = &run.place else {
            return seen;
        };
        seen.life = match Process::runs(&place.process) {
            Some(true) => Life::Alive,
            Some(false) => Life::Ended,
            None => Life::Unknown,
        };
        if seen.life != Life::Alive {
            return seen;
        }
        let now = self.now;
        if let Some((_, list)) = self.daemon(&place.daemon)
            && let Some(session) = place::session(list, place)
        {
            let program = run.program.as_deref().unwrap_or_default();
            let (doing, since) = doing(session, program, now);
            seen.doing = Some(doing);
            seen.since_ms = Some(since);
            seen.output_ms = (session.active_ms > 0).then_some(session.active_ms);
        }
        seen
    }
}

/// Why a run makes no progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stall {
    Unregistered,
    Ended,
    Waiting,
    Error,
    Idle,
}

impl Stall {
    pub fn word(self) -> &'static str {
        match self {
            Self::Unregistered => "unregistered",
            Self::Ended => "ended",
            Self::Waiting => "waiting",
            Self::Error => "error",
            Self::Idle => "idle",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Stalled(Stall, String),
    /// Seen at work, or at rest for a reason the lead already has.
    Working,
    /// Not enough seen to say either.
    Unknown,
}

const REGISTER_MS: u64 = 60_000;
/// A permission prompt that a rule answers is gone sooner.
const WAITING_MS: u64 = 10_000;
/// A worker that does not report its state may just run a long silent command.
const SILENT_TIMES: u64 = 5;

/// How long a worker may rest without a report before the lead hears of it.
pub(super) fn idle_ms() -> u64 {
    std::env::var("SUBLINE_CODE_IDLE_SECONDS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .unwrap_or(120)
        .saturating_mul(1000)
}

pub(super) fn age(ms: u64) -> String {
    match ms / 1000 {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86400 => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
        s => format!("{}d", s / 86400),
    }
}

/// `open` is the stall already known for this run, which a change between two
/// kinds of rest does not end.
pub(super) fn judge(
    run: &Assigned,
    seen: &Seen,
    open: Option<&str>,
    now: u64,
    idle: u64,
) -> Verdict {
    let stalled = |kind, reason: String| Verdict::Stalled(kind, reason);
    if run.state == "starting" {
        // A run from before times were recorded has waited longer than this.
        let waited = run
            .started_ms
            .map_or(u64::MAX, |at| now.saturating_sub(at.max(0) as u64));
        return if waited < REGISTER_MS {
            Verdict::Unknown
        } else {
            stalled(
                Stall::Unregistered,
                "the worker never registered after its launch".into(),
            )
        };
    }
    if run.state != "running" {
        return Verdict::Unknown;
    }
    if seen.life == Life::Ended {
        return stalled(
            Stall::Ended,
            "its process is gone and it sent no report".into(),
        );
    }
    let (Some(doing), Some(since)) = (seen.doing, seen.since_ms) else {
        return Verdict::Unknown;
    };
    let lasted = now.saturating_sub(since);
    let silent = now.saturating_sub(seen.output_ms.unwrap_or(since));
    // The lead already has the question, or the children it waits for.
    let excused = run.question.is_some() || run.open_children > 0;
    match doing {
        Doing::Waiting if lasted >= WAITING_MS => stalled(
            Stall::Waiting,
            "its session waits for a permission or an answer".into(),
        ),
        Doing::Waiting if open.is_none() => Verdict::Unknown,
        Doing::Error => stalled(Stall::Error, "its last turn ended on an error".into()),
        Doing::Idle if !excused && (lasted >= idle || matches!(open, Some("idle" | "error"))) => {
            stalled(
                Stall::Idle,
                format!("idle for {} without a report", age(lasted)),
            )
        }
        Doing::Busy | Doing::Quiet if !excused && silent >= idle.saturating_mul(SILENT_TIMES) => {
            stalled(
                Stall::Idle,
                format!("nothing written for {} and no report", age(silent)),
            )
        }
        // Silence only ends with new output, not with a glance in between.
        Doing::Quiet if open == Some("idle") => Verdict::Unknown,
        _ => Verdict::Working,
    }
}
