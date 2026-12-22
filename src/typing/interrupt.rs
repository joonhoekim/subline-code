//! Stop the turn of an agent with the key that its user would press.
use super::{HELD, KEYS_APART, Typing, Who, Why, ready};
use crate::{
    sessions,
    tasks::{
        observe::{self, Doing},
        place,
    },
    transcript::{Kind, stopped::Stopped},
};
use anyhow::Result;
use std::{
    thread,
    time::{Duration, Instant},
};
use subline_core::Place;
use subline_terminal_proto::{Activity, SessionId, SessionInfo, Stream, kitty};

#[derive(Debug, PartialEq, Eq)]
pub enum Interrupted {
    /// Its hook or its record says that the turn ended.
    Stopped,
    /// There was no turn to stop, and no key was sent.
    Resting,
    /// No key was sent.
    Refused(Why),
    /// The key went in, and nothing says that it helped.
    Unproven,
}

/// How long an agent may take to say that it stopped.
const PROOF_WITHIN: Duration = Duration::from_secs(8);
const ESCAPE: &[u8] = b"\x1b";
/// The same key for a program that asked for unambiguous ones.
const ESCAPE_APART: &[u8] = b"\x1b[27u";

/// How often the agent wants its key, which is Escape for all of these.
pub(super) fn presses(program: &str) -> Option<usize> {
    match program {
        "claude" | "codex" | "gemini" => Some(1),
        "opencode" => Some(2),
        _ => None,
    }
}

/// Whether there is a turn to stop. Without a report nothing would tell whether
/// the key helped, and at rest the same key can open a menu.
fn at_work(s: &SessionInfo, program: &str) -> std::result::Result<bool, Why> {
    ready(s, Who::Worker(program))?;
    if !observe::hooked(s) {
        return Err(Why::NoReport);
    }
    Ok(observe::doing(s, program, observe::now_ms()).0 == Doing::Busy)
}

fn look(stream: &mut Stream, to: &Place) -> Result<Option<SessionInfo>> {
    let list = sessions::list(stream)?;
    Ok(place::session(&list, to).cloned())
}

/// The record of the conversation that runs there, from now on.
fn record(s: &SessionInfo) -> Option<Stopped> {
    let agent = s.agents.first()?;
    let (path, kind) = Kind::of(agent.resume.as_deref(), agent.transcript.as_deref())?;
    Stopped::from_now(&path, kind).ok()
}

/// Whether its report changed from busy to rest since the key.
fn rests(s: &SessionInfo, since_ms: u64) -> bool {
    let rest = |state| matches!(state, Activity::Idle | Activity::Done | Activity::Error);
    s.status.as_ref().is_some_and(|status| rest(status.state))
        && s.told.is_some_and(|told| told.changed_ms >= since_ms)
}

pub fn interrupt(stream: &mut Stream, to: &Place, program: &str) -> Result<Interrupted> {
    let Some(presses) = presses(program) else {
        return Ok(Interrupted::Refused(Why::NoStop));
    };
    let ask = |stream: &mut Stream| -> Result<_> {
        Ok(match look(stream, to)? {
            Some(s) => at_work(&s, program).map(|busy| busy.then_some(s)),
            None => Err(Why::Gone),
        })
    };
    let keys = Typing {
        id: SessionId(to.session),
        text: "",
        enter: true,
        take_back: false,
        shell: false,
        from: None,
    };
    match ask(stream)? {
        Err(why) => return Ok(Interrupted::Refused(why)),
        Ok(None) => return Ok(Interrupted::Resting),
        Ok(Some(_)) => {}
    }
    let held = Instant::now();
    match keys.hold(stream)? {
        (true, _) => {}
        (false, true) => return Ok(Interrupted::Refused(Why::Draft)),
        _ => return Ok(Interrupted::Refused(Why::Held)),
    }
    // The turn may have ended, or a question come up, before the hold.
    let pressed = match ask(stream) {
        Ok(Ok(Some(session))) => press(stream, &keys, &session, presses).map(Ok),
        Ok(Ok(None)) => Ok(Err(Interrupted::Resting)),
        Ok(Err(why)) => Ok(Err(Interrupted::Refused(why))),
        Err(e) => Err(e),
    };
    let (since, record) = match pressed {
        Ok(Ok(pressed)) => pressed,
        Ok(Err(outcome)) => {
            keys.release(stream);
            return Ok(outcome);
        }
        Err(e) => {
            keys.release(stream);
            return Err(e);
        }
    };
    let proven = |s: &SessionInfo| {
        rests(s, since) || record.as_ref().is_some_and(|r| r.seen().unwrap_or(false))
    };
    let mut outcome = settle(stream, to, held + HELD, proven);
    keys.release(stream);
    if matches!(outcome, Ok(Interrupted::Unproven)) {
        outcome = settle(stream, to, held + PROOF_WITHIN, proven);
    }
    outcome
}

/// Look until the turn is over. The report comes a moment after the key, and
/// until then the agent looks busy to everybody. So the hold stays for the first
/// part of this, or a second sender would press again, and at rest that key
/// opens a menu.
fn settle(
    stream: &mut Stream,
    to: &Place,
    until: Instant,
    proven: impl Fn(&SessionInfo) -> bool,
) -> Result<Interrupted> {
    while Instant::now() < until {
        thread::sleep(KEYS_APART);
        match look(stream, to)? {
            None => return Ok(Interrupted::Refused(Why::Gone)),
            Some(session) if proven(&session) => return Ok(Interrupted::Stopped),
            Some(_) => {}
        }
    }
    Ok(Interrupted::Unproven)
}

/// Press the key under a hold that began at `held`, and keep that until the
/// agent rests or the hold is over.
pub(super) fn escape_once(
    stream: &mut Stream,
    keys: &Typing<'_>,
    to: &Place,
    presses: usize,
    held: Instant,
) -> Result<()> {
    let since = observe::now_ms();
    escape(stream, keys, presses)?;
    // The key went in, whatever is seen of it.
    let _ = settle(stream, to, held + HELD, |s| rests(s, since));
    Ok(())
}

/// When the key went in, and the record from just before it.
fn press(
    stream: &mut Stream,
    keys: &Typing<'_>,
    session: &SessionInfo,
    presses: usize,
) -> Result<(u64, Option<Stopped>)> {
    let record = record(session);
    let since = observe::now_ms();
    escape(stream, keys, presses)?;
    Ok((since, record))
}

/// Press Escape as the program in the session reads it.
fn escape(stream: &mut Stream, keys: &Typing<'_>, presses: usize) -> Result<()> {
    let screen = observe::peek(stream, keys.id, 1);
    let apart =
        screen.is_some_and(|s| s.modes.kitty & (kitty::DISAMBIGUATE | kitty::ALL_AS_ESCAPES) != 0);
    let key = if apart { ESCAPE_APART } else { ESCAPE };
    for _ in 0..presses {
        keys.send(stream, key.to_vec(), None)?;
        thread::sleep(KEYS_APART);
    }
    Ok(())
}
