//! What each worker's session shows right now. Nothing in slc runs all the time,
//! so the lead's commands look when they run and record the stalls they find.
use super::{approvals, conversation, place, tell};
use crate::{
    ports::Process,
    sessions::clean,
    transcript::{Kind, last},
};
use anyhow::Result;
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};
use subline_core::{Assigned, Place, Scope, Store};
use subline_terminal_proto::{
    self as wire, Act, Activity, Notice, Request, SessionId, SessionInfo, Stream, Teller,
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
pub(crate) enum Doing {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Seen {
    pub life: Life,
    pub doing: Option<Doing>,
    /// When it began doing that, in milliseconds since the Unix epoch.
    pub since_ms: Option<u64>,
    pub output_ms: Option<u64>,
    /// The work it left running at rest. It goes on by itself when that ends.
    pub background: Option<String>,
    /// When the usage limit resets at which its last turn ended.
    pub resets_ms: Option<u64>,
}

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    now_ms() / 1000
}

pub(crate) fn now_ms() -> u64 {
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

/// Whether the agent itself reports what it does.
pub(crate) fn hooked(s: &SessionInfo) -> bool {
    s.status.is_some() && s.told.is_some_and(|t| t.by != Teller::Command)
}

/// A worker's supervisor is the session's program, so the daemon cannot name the
/// agent below it. The recorded program stands in for it.
pub(crate) fn doing(s: &SessionInfo, program: &str, now: u64) -> (Doing, u64) {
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

    fn last_lines(&mut self, run: &Assigned, kind: Stall) -> String {
        let Some(place) = &run.place else {
            return String::new();
        };
        let Some((stream, list)) = self.daemon(&place.daemon) else {
            return String::new();
        };
        match place::session(list, place).cloned() {
            Some(session) => last_lines(stream, &session, kind),
            None => String::new(),
        }
    }

    pub fn look(&mut self, run: &Assigned) -> Seen {
        let mut seen = Seen {
            life: Life::Unknown,
            doing: None,
            since_ms: None,
            output_ms: None,
            background: None,
            resets_ms: None,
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
            let background = session.background.as_deref();
            seen.background = background.map(|text| super::short(text, 100));
            if matches!(doing, Doing::Error | Doing::Idle) {
                seen.resets_ms = resets(session);
            }
        }
        seen
    }
}

/// What the agent's record says of the end of its last turn, in milliseconds.
fn resets(session: &SessionInfo) -> Option<u64> {
    let agent = session.agents.first()?;
    let (path, kind) = Kind::of(agent.resume.as_deref(), agent.transcript.as_deref())?;
    if !last::tells(kind) {
        return None;
    }
    let (_, end) = last::read(&path, kind, None).ok()??;
    end.resets?.checked_mul(1000)
}

/// Lines of a session kept with a stall, and the characters of each.
const SCREEN: (usize, usize) = (12, 200);

fn excerpt(lines: &[String]) -> String {
    let lines: Vec<_> = lines
        .iter()
        .map(|line| clean(line))
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(SCREEN.0)..]
        .iter()
        .map(|line| line.trim_end().chars().take(SCREEN.1).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The screen of a session, up to `rows` rows from the bottom.
pub(crate) fn peek(stream: &mut Stream, id: SessionId, rows: u16) -> Option<wire::Screen> {
    let act = Act::Peek { offset: 0, rows };
    wire::write(stream, &Request::numbered(id, act)).ok()?;
    loop {
        match wire::read(stream).ok()?? {
            Notice::Peek { screen, .. } => return screen,
            Notice::Error(_) => return None,
            _ => {}
        }
    }
}

/// The last lines of a session. An agent's own words come before its screen,
/// which ends in an input box, except where the screen has the question.
fn last_lines(stream: &mut Stream, session: &SessionInfo, kind: Stall) -> String {
    if kind != Stall::Waiting && session.said_ms.is_some() && !session.tail.is_empty() {
        return excerpt(&session.tail);
    }
    peek(stream, session.id, 40).map_or_else(String::new, |screen| excerpt(&screen.lines()))
}

/// The last lines of the session this supervisor runs in, before it goes away.
/// The terminal may still be reading what the command wrote last, so look until
/// two looks agree, for half a second at most.
pub(super) fn own_last_lines(place: &Place) -> String {
    let Ok(mut stream) = place::connect(&place.daemon) else {
        return String::new();
    };
    let mut last = String::new();
    for _ in 0..10 {
        let Some(screen) = peek(&mut stream, SessionId(place.session), 40) else {
            break;
        };
        let now = excerpt(&screen.lines());
        if !now.is_empty() && now == last {
            break;
        }
        last = now;
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    last
}

/// Look at the unfinished runs in scope and record which of them stalled or went
/// on. Finished runs come back as they are.
pub(super) fn pass(db: &mut Store, scope: &Scope) -> Result<(Vec<(Assigned, Seen)>, u64)> {
    let mut observer = Observer::new();
    let now = observer.now;
    let idle = idle_ms();
    let mut rows = Vec::new();
    for mut run in db.assigned(scope)? {
        let seen = observer.look(&run);
        // The request says more than that the session waits for something.
        if run.state == "running"
            && seen.life == Life::Alive
            && let Some(place) = &run.place
        {
            approvals::record(db, &mut observer, run.run, place)?;
            if let Some((_, list)) = observer.daemon(&place.daemon)
                && let Some(session) = place::session(list, place)
            {
                conversation::keep(db, run.run, session)?;
            }
            run.approval = db.oldest_approval(run.run)?;
        }
        let open = run.stall.as_ref().map(|(kind, _)| kind.as_str());
        let resets = seen.resets_ms.and_then(|ms| i64::try_from(ms).ok());
        match judge(&run, &seen, open, now, idle) {
            Verdict::Stalled(kind, reason)
                if open != Some(kind.word()) || kind == Stall::Limit && resets != run.resets_ms =>
            {
                // The reset time says all, and the screen only repeats it.
                let screen = match kind {
                    Stall::Limit => String::new(),
                    _ => observer.last_lines(&run, kind),
                };
                let resets = resets.filter(|_| kind == Stall::Limit);
                if db.stall(run.run, &run.state, kind.word(), &reason, &screen, resets)? {
                    run.stall = Some((kind.word().into(), reason));
                    run.resets_ms = resets;
                }
            }
            Verdict::Working if open.is_some() => {
                db.end_stall(run.run)?;
                run.stall = None;
                run.resets_ms = None;
            }
            _ => {}
        }
        rows.push((run, seen));
    }
    db.raise_unread(now as i64)?;
    let untyped = db.untyped()?;
    for (run, _) in rows.iter().filter(|(run, _)| untyped.contains(&run.run)) {
        // It stays in the store either way and is tried again at the next look.
        let _ = tell::point(db, &mut observer, run);
    }
    Ok((rows, now))
}

/// Why a run makes no progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stall {
    Unregistered,
    Ended,
    Waiting,
    Error,
    Idle,
    /// Not stuck: its agent goes on once a usage limit has reset.
    Limit,
}

impl Stall {
    pub fn word(self) -> &'static str {
        match self {
            Self::Unregistered => "unregistered",
            Self::Ended => "ended",
            Self::Waiting => "waiting",
            Self::Error => "error",
            Self::Idle => "idle",
            Self::Limit => subline_core::LIMIT,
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
/// How long after the reset an agent may take to go on. Claude Code does so by
/// itself after some minutes, and `slc continue` waits for that.
const GOES_ON_MS: u64 = 10 * 60_000;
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

pub(crate) fn age(ms: u64) -> String {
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
    // Waiting for a limit is no fault, and afterwards the reason says more.
    let after = match seen.resets_ms {
        Some(at) if now < at.saturating_add(GOES_ON_MS) => {
            return stalled(Stall::Limit, "waits for a usage limit".into());
        }
        Some(_) => ", and its usage limit has reset",
        None => "",
    };
    match doing {
        Doing::Waiting if run.approval.is_some() => Verdict::Working,
        Doing::Waiting if lasted >= WAITING_MS => stalled(
            Stall::Waiting,
            "its session waits for a permission or an answer".into(),
        ),
        Doing::Waiting if open.is_none() => Verdict::Unknown,
        Doing::Error => stalled(
            Stall::Error,
            format!("its last turn ended on an error{after}"),
        ),
        // The daemon turns an error into rest once somebody looked at the session.
        Doing::Idle if open == Some("error") => Verdict::Unknown,
        // It may never end, for example a server that was started for a test.
        Doing::Idle if seen.background.is_some() && lasted < idle.saturating_mul(SILENT_TIMES) => {
            Verdict::Working
        }
        Doing::Idle if !excused && (lasted >= idle || open == Some("idle")) => stalled(
            Stall::Idle,
            match &seen.background {
                Some(work) => format!(
                    "at rest for {} and no report, after it left this running: {work}",
                    age(lasted)
                ),
                None => format!("at rest for {} and no report{after}", age(lasted)),
            },
        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: u64 = 120_000;
    const NOW: u64 = 10_000_000;

    fn run(state: &str) -> Assigned {
        Assigned {
            progress: None,
            failed: false,
            resets_ms: None,
            task: 1,
            run: 1,
            root: "/repo".into(),
            goal: String::new(),
            owner: String::new(),
            state: state.into(),
            decision: None,
            session: Some("3".into()),
            place: None,
            program: None,
            parent_run: None,
            started_ms: Some(NOW as i64 - 1000),
            last_event: None,
            question: None,
            unconfirmed_reply: None,
            unread: 0,
            unread_since_ms: None,
            approval: None,
            stall: None,
            open_children: 0,
        }
    }

    fn seen(doing: Doing, lasted: u64) -> Seen {
        Seen {
            life: Life::Alive,
            doing: Some(doing),
            since_ms: Some(NOW - lasted),
            output_ms: Some(NOW - lasted),
            background: None,
            resets_ms: None,
        }
    }

    #[test]
    fn a_usage_limit_is_waited_for_and_a_stall_only_some_time_after_its_reset() {
        let at = |doing, resets| Seen {
            resets_ms: Some(resets),
            ..seen(doing, IDLE)
        };
        let run = run("running");
        for doing in [Doing::Error, Doing::Idle] {
            for resets in [NOW + 9_000_000, NOW - GOES_ON_MS + 1] {
                assert_eq!(kind(&run, at(doing, resets), None), Some(Stall::Limit));
            }
        }
        let late = NOW - GOES_ON_MS;
        let late = |doing| judge(&run, &at(doing, late), Some("limit"), NOW, IDLE);
        for (doing, expected) in [(Doing::Error, Stall::Error), (Doing::Idle, Stall::Idle)] {
            let Verdict::Stalled(kind, why) = late(doing) else {
                panic!("expected a stall")
            };
            assert_eq!(kind, expected);
            assert!(why.contains("usage limit has reset"), "{why}");
        }
    }

    #[test]
    fn rest_beside_running_work_counts_as_a_stall_only_after_the_long_time() {
        let waits = |lasted| Seen {
            background: Some("make".into()),
            ..seen(Doing::Idle, lasted)
        };
        let run = run("running");
        let long = IDLE * SILENT_TIMES;
        assert_eq!(kind(&run, waits(long - 1), None), None);
        assert_eq!(kind(&run, waits(long - 1), Some("idle")), None);
        let Verdict::Stalled(Stall::Idle, why) = judge(&run, &waits(long), None, NOW, IDLE) else {
            panic!("expected a stall")
        };
        assert!(why.contains("left this running: make"), "{why}");
    }

    fn kind(run: &Assigned, seen: Seen, open: Option<&str>) -> Option<Stall> {
        match judge(run, &seen, open, NOW, IDLE) {
            Verdict::Stalled(kind, _) => Some(kind),
            _ => None,
        }
    }

    #[test]
    fn each_way_to_stop_has_its_own_patience() {
        let r = run("running");
        for (doing, lasted, expected) in [
            (Doing::Waiting, 2_000, None),
            (Doing::Waiting, 10_000, Some(Stall::Waiting)),
            (Doing::Error, 0, Some(Stall::Error)),
            (Doing::Idle, 119_000, None),
            (Doing::Idle, 120_000, Some(Stall::Idle)),
            (Doing::Quiet, 599_000, None),
            (Doing::Quiet, 600_000, Some(Stall::Idle)),
            // It said it works, but a working agent draws something.
            (Doing::Busy, 600_000, Some(Stall::Idle)),
        ] {
            assert_eq!(
                kind(&r, seen(doing, lasted), None),
                expected,
                "{doing:?} {lasted}"
            );
        }
        let gone = Seen {
            life: Life::Ended,
            ..seen(Doing::Busy, 0)
        };
        assert_eq!(kind(&r, gone.clone(), None), Some(Stall::Ended));
        assert_eq!(kind(&run("review"), gone, None), None);
    }

    #[test]
    fn a_launch_that_never_registers_stalls_after_a_minute() {
        let nothing = Seen {
            life: Life::Unknown,
            doing: None,
            since_ms: None,
            output_ms: None,
            background: None,
            resets_ms: None,
        };
        let mut r = run("starting");
        assert_eq!(kind(&r, nothing.clone(), None), None);
        r.started_ms = Some(NOW as i64 - 60_000);
        assert_eq!(kind(&r, nothing.clone(), None), Some(Stall::Unregistered));
        // Without evidence a registered run is neither at work nor stalled.
        assert_eq!(
            judge(&run("running"), &nothing, None, NOW, IDLE),
            Verdict::Unknown
        );
    }

    #[test]
    fn resting_for_the_lead_or_for_children_is_no_stall() {
        let mut held = run("running");
        held.approval = Some((1, "Bash: make".into()));
        assert_eq!(kind(&held, seen(Doing::Waiting, 20_000), None), None);
        let mut asked = run("running");
        asked.question = Some((1, "which".into()));
        let mut parent = run("running");
        parent.open_children = 1;
        for r in [asked, parent] {
            assert_eq!(kind(&r, seen(Doing::Idle, IDLE * 9), None), None);
            // A permission prompt still blocks it.
            assert_eq!(
                kind(&r, seen(Doing::Waiting, 20_000), None),
                Some(Stall::Waiting)
            );
        }
    }

    #[test]
    fn a_change_between_two_kinds_of_rest_is_the_same_stall() {
        let r = run("running");
        assert_eq!(
            kind(&r, seen(Doing::Idle, 1000), Some("idle")),
            Some(Stall::Idle)
        );
        let seen_error = judge(&r, &seen(Doing::Idle, IDLE), Some("error"), NOW, IDLE);
        assert_eq!(seen_error, Verdict::Unknown);
        let busy = judge(&r, &seen(Doing::Busy, 100), Some("idle"), NOW, IDLE);
        assert_eq!(busy, Verdict::Working);
        // The prompt was answered, so that stall is over.
        let rest = judge(&r, &seen(Doing::Idle, 1000), Some("waiting"), NOW, IDLE);
        assert_eq!(rest, Verdict::Working);
    }

    #[test]
    fn an_excerpt_keeps_the_last_written_lines_without_controls() {
        let mut lines: Vec<String> = (0..20).map(|n| format!("line {n}\x1b[2J")).collect();
        lines.push("가".repeat(300));
        lines.push("   ".into());
        let text = excerpt(&lines);
        assert_eq!(text.lines().count(), SCREEN.0);
        assert!(!text.contains('\x1b') && text.starts_with("line 9"));
        assert_eq!(text.lines().last().unwrap().chars().count(), SCREEN.1);
    }
}
