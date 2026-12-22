//! Stop the turn of an agent with the key that its user would press.
use super::{KEYS_APART, Typing, Who, Why, ready};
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
    path::Path,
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
fn presses(program: &str) -> Option<usize> {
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
    let path = agent.transcript.as_deref()?;
    let kind = Kind::of(agent.resume.as_deref(), Some(path))?;
    Stopped::from_now(Path::new(path), kind).ok()
}

/// Whether its report changed from busy to rest since the key.
fn rests(s: &SessionInfo, since_ms: u64) -> bool {
    let rest = |state| matches!(state, Activity::Idle | Activity::Done | Activity::Error);
    s.status.as_ref().is_some_and(|status| rest(status.state))
        && s.told.is_some_and(|told| told.changed_ms >= since_ms)
}

pub fn interrupt(stream: &mut Stream, to: &Place, program: &str) -> Result<Interrupted> {
    let Some(presses) = presses(program) else {
        return Ok(Interrupted::Refused(Why::NoKey));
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
    keys.release(stream);
    let (since, record) = match pressed? {
        Ok(pressed) => pressed,
        Err(outcome) => return Ok(outcome),
    };
    let start = Instant::now();
    while start.elapsed() < PROOF_WITHIN {
        thread::sleep(KEYS_APART);
        let Some(session) = look(stream, to)? else {
            return Ok(Interrupted::Refused(Why::Gone));
        };
        if rests(&session, since) || record.as_ref().is_some_and(|r| r.seen().unwrap_or(false)) {
            return Ok(Interrupted::Stopped);
        }
    }
    Ok(Interrupted::Unproven)
}

/// When the key went in, and the record from just before it.
fn press(
    stream: &mut Stream,
    keys: &Typing<'_>,
    session: &SessionInfo,
    presses: usize,
) -> Result<(u64, Option<Stopped>)> {
    let screen = observe::peek(stream, keys.id, 1);
    let apart = screen.is_some_and(|s| s.modes.kitty & kitty::DISAMBIGUATE != 0);
    let key = if apart { ESCAPE_APART } else { ESCAPE };
    let record = record(session);
    let since = observe::now_ms();
    for _ in 0..presses {
        keys.send(stream, key.to_vec(), None)?;
        thread::sleep(KEYS_APART);
    }
    Ok((since, record))
}
