//! One fixed line typed into an agent's session. Never into a draft, a question
//! or a program that is no agent, and never sent before it shows on the screen.
use super::{
    observe::{self, Doing},
    place,
};
use anyhow::Result;
use std::{
    thread,
    time::{Duration, Instant},
};
use subline_core::Place;
use subline_terminal_proto::{
    self as wire, Act, Notice, Request, Screen, SessionId, SessionInfo, Stream, activity,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Typed {
    Sent,
    /// Nothing reached the session.
    Refused(&'static str),
    /// The session did not show the line, so it was taken back and not sent.
    NotShown,
}

/// A daemon ends a hold after three seconds. The whole exchange fits in that.
const SHOWN_WITHIN: Duration = Duration::from_secs(1);
const KEYS_APART: Duration = Duration::from_millis(50);
const CLEAR_LINE: &[u8] = b"\x15";

fn send(stream: &mut Stream, id: SessionId, bytes: &[u8]) -> std::io::Result<()> {
    let bytes = bytes.to_vec();
    wire::write(
        stream,
        &Request::numbered(id, Act::Send { bytes, from: None }),
    )
}

fn hold(stream: &mut Stream, id: SessionId) -> Option<(bool, bool)> {
    let act = Act::Hold { unless_draft: true };
    wire::write(stream, &Request::numbered(id, act)).ok()?;
    loop {
        match wire::read(stream).ok()?? {
            Notice::Held { taken, draft } => return Some((taken, draft)),
            Notice::Error(_) => return None,
            _ => {}
        }
    }
}

/// The rows where `line` begins. Its start is enough, as an input box may wrap it.
fn rows_with(screen: &Screen, line: &str) -> Vec<usize> {
    let squeeze = |s: &str| -> String { s.chars().filter(|c| !c.is_whitespace()).collect() };
    let start: String = squeeze(line).chars().take(16).collect();
    let rows = screen.text();
    (0..rows.len())
        .filter(|&i| squeeze(&rows[i]).contains(&start))
        .collect()
}

/// Whose session it is.
#[derive(Clone, Copy)]
pub(super) enum Who<'a> {
    /// Its program as launched. An agent queues what is typed while it works.
    Worker(&'a str),
    /// The agent that asked to be woken. Only between two of its turns.
    Lead(&'a str),
}

/// A person who used the session this recently may be about to type.
const JUST_USED_MS: u64 = 3_000;

/// Whether a line may be typed now, or why not.
fn ready(s: &SessionInfo, who: Who<'_>) -> std::result::Result<(), &'static str> {
    let now = observe::now_ms();
    match who {
        Who::Worker(program) => {
            if !activity::agent(program) && !observe::hooked(s) {
                return Err("no known agent runs in its session");
            }
            match observe::doing(s, program, now).0 {
                Doing::Waiting => Err("its session waits for a permission or an answer"),
                _ => Ok(()),
            }
        }
        Who::Lead(program) => {
            // Without the agent in front, a shell would run the line. Without a
            // report, a permission prompt looks like rest.
            if s.program.as_deref() != Some(program) || s.status.is_none() {
                return Err("the agent is not in front in its session");
            }
            match observe::doing(s, program, now).0 {
                Doing::Waiting => Err("the lead waits for a permission or an answer"),
                Doing::Idle | Doing::Error if now.saturating_sub(s.used_ms) < JUST_USED_MS => {
                    Err("a person is using the session")
                }
                Doing::Idle | Doing::Error => Ok(()),
                _ => Err("the lead is working"),
            }
        }
    }
}

/// Type `line` and Enter. `claim` runs last before the first key. Its false leaves the session alone.
pub(super) fn line(
    stream: &mut Stream,
    place: &Place,
    who: Who<'_>,
    line: &str,
    claim: impl FnOnce() -> Result<bool>,
) -> Result<Typed> {
    let id = SessionId(place.session);
    let look = |stream: &mut Stream| -> Result<std::result::Result<(), &'static str>> {
        let list = crate::sessions::list(stream)?;
        Ok(match place::session(&list, place) {
            Some(session) => ready(session, who),
            None => Err("its session is gone"),
        })
    };
    if let Err(why) = look(stream)? {
        return Ok(Typed::Refused(why));
    }
    match hold(stream, id) {
        Some((true, _)) => {}
        Some((false, true)) => return Ok(Typed::Refused("its input holds unsent text")),
        _ => return Ok(Typed::Refused("another program types there")),
    }
    let typed = held(stream, id, line, look, claim);
    let _ = wire::write(stream, &Request::numbered(id, Act::Release));
    // The answer to a list shows that the daemon took all of it.
    let _ = crate::sessions::list(stream);
    typed
}

fn held(
    stream: &mut Stream,
    id: SessionId,
    line: &str,
    look: impl Fn(&mut Stream) -> Result<std::result::Result<(), &'static str>>,
    claim: impl FnOnce() -> Result<bool>,
) -> Result<Typed> {
    const ROWS: u16 = 200;
    // A prompt may have come up before the hold.
    if let Err(why) = look(stream)? {
        return Ok(Typed::Refused(why));
    }
    let Some(before) = observe::peek(stream, id, ROWS) else {
        return Ok(Typed::Refused("its screen cannot be read"));
    };
    if !before.modes.bracketed_paste {
        return Ok(Typed::Refused("its program takes no pasted text now"));
    }
    if !claim()? {
        return Ok(Typed::Refused("the line is no longer needed"));
    }
    let old = rows_with(&before, line);
    send(stream, id, format!("\x1b[200~{line}\x1b[201~").as_bytes())?;
    let start = Instant::now();
    loop {
        thread::sleep(KEYS_APART);
        let shown = observe::peek(stream, id, ROWS).is_some_and(|now| {
            let rows = rows_with(&now, line);
            rows.len() > old.len() || rows.iter().any(|row| !old.contains(row))
        });
        if shown {
            break;
        }
        if start.elapsed() >= SHOWN_WITHIN {
            send(stream, id, CLEAR_LINE)?;
            return Ok(Typed::NotShown);
        }
    }
    // In a write of its own, or the agent reads it as part of the pasted text.
    send(stream, id, b"\r")?;
    thread::sleep(KEYS_APART);
    Ok(Typed::Sent)
}
