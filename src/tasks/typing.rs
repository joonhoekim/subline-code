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
    self as wire, Act, Notice, Request, SessionId, SessionInfo, Stream, activity,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Typed {
    Sent,
    /// Nothing reached the session, or it was taken back before Enter.
    Refused(&'static str),
    /// The line went in and was not sent, for a reason that holds for a while.
    Unsent(&'static str),
}

/// A daemon ends a hold after three seconds. Then keys of a person go in between,
/// so no key follows later than this, and the first one leaves time for the rest.
const HELD: Duration = Duration::from_millis(2_500);
const START_WITHIN: Duration = Duration::from_secs(1);
const SHOWN_WITHIN: Duration = Duration::from_secs(1);
const KEYS_APART: Duration = Duration::from_millis(50);
const CLEAR_LINE: &[u8] = b"\x15";
const BACKSPACE: u8 = 0x7f;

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

/// The rows where `line` begins, and whether other text stands before it there.
/// Its start is enough, as an input box may wrap it.
fn rows_with(rows: &[String], line: &str) -> Vec<(usize, bool)> {
    let squeeze = |s: &str| -> String { s.chars().filter(|c| !c.is_whitespace()).collect() };
    let start: String = squeeze(line).chars().take(16).collect();
    rows.iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let row = squeeze(row);
            let at = row.rfind(&start)?;
            Some((i, row[..at].contains(char::is_alphanumeric)))
        })
        .collect()
}

/// Whether the line came up again below or beside those from before. Output that
/// scrolls moves an old one up, which is no sign of a new one.
fn appeared(old: &[(usize, bool)], now: &[(usize, bool)]) -> bool {
    let last = |rows: &[(usize, bool)]| rows.last().map(|(row, _)| *row);
    now.len() > old.len() || last(now) > last(old)
}

/// Whose session it is.
#[derive(Clone, Copy)]
pub(super) enum Who<'a> {
    /// Its program as launched. An agent queues what is typed while it works.
    Worker(&'a str),
    /// The agent that asked to be woken. Only between two of its turns.
    Lead(&'a str),
    /// Of the user, who sends a line from elsewhere. It may be at work.
    User,
}

/// A person who used the session this recently may be about to type.
const JUST_USED_MS: u64 = 3_000;

/// Whether a line may be typed now, or why not.
fn ready(s: &SessionInfo, who: Who<'_>) -> std::result::Result<(), &'static str> {
    let now = observe::now_ms();
    if !s.permissions.is_empty() {
        return Err("its session waits for a permission or an answer");
    }
    match who {
        Who::User => {
            // What a session reported outlives its agent, and then a shell
            // would run the line.
            let program = s.program.as_deref().unwrap_or_default();
            let program = program.rsplit('/').next().unwrap_or_default();
            if !activity::agent(program) {
                return Err("no agent is in front in that session");
            }
            if !observe::hooked(s) {
                return Err(
                    "its agent does not report what it does, so a permission prompt would look like rest. Set up its hook on the computer (subline-terminal hook)",
                );
            }
            match observe::doing(s, program, now).0 {
                Doing::Waiting => Err("its session waits for a permission or an answer"),
                _ => Ok(()),
            }
        }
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
            if s.program.as_deref() != Some(program) || !observe::hooked(s) {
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
    let since = Instant::now();
    match hold(stream, id) {
        Some((true, _)) => {}
        Some((false, true)) => return Ok(Typed::Refused("its input holds unsent text")),
        _ => return Ok(Typed::Refused("another program types there")),
    }
    let typed = held(stream, id, line, since, look, claim);
    let _ = wire::write(stream, &Request::numbered(id, Act::Release));
    // The answer to a list shows that the daemon took all of it.
    let _ = crate::sessions::list(stream);
    typed
}

fn held(
    stream: &mut Stream,
    id: SessionId,
    line: &str,
    since: Instant,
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
    // The store may have been busy for a while.
    if since.elapsed() >= START_WITHIN {
        return Ok(Typed::Refused("the session or the task store was slow"));
    }
    let old = rows_with(&before.text(), line);
    send(stream, id, format!("\x1b[200~{line}\x1b[201~").as_bytes())?;
    let start = Instant::now();
    let beside_text = loop {
        thread::sleep(KEYS_APART);
        if let Some(now) = observe::peek(stream, id, ROWS) {
            let rows = rows_with(&now.text(), line);
            if appeared(&old, &rows) {
                break rows.last().is_some_and(|(_, beside)| *beside);
            }
        }
        if start.elapsed() >= SHOWN_WITHIN {
            send(stream, id, CLEAR_LINE)?;
            return Ok(Typed::Unsent(
                "its session did not show the line, so it was not sent",
            ));
        }
    };
    // The daemon forgets a draft when it restarts, and the screen still has it.
    // Only the line itself goes away again.
    if beside_text {
        send(stream, id, &vec![BACKSPACE; line.chars().count()])?;
        return Ok(Typed::Unsent("its input holds unsent text"));
    }
    // A prompt that came up meanwhile would take the Enter as its answer.
    if let Err(why) = look(stream)? {
        send(stream, id, CLEAR_LINE)?;
        return Ok(Typed::Refused(why));
    }
    if since.elapsed() >= HELD {
        return Ok(Typed::Unsent(
            "its session was slow, so the line was not sent",
        ));
    }
    // In a write of its own, or the agent reads it as part of the pasted text.
    send(stream, id, b"\r")?;
    thread::sleep(KEYS_APART);
    Ok(Typed::Sent)
}

#[cfg(test)]
mod tests {
    use super::{appeared as appeared_at, rows_with};

    fn appeared(old: &[usize], now: &[usize]) -> bool {
        let rows = |r: &[usize]| r.iter().map(|&i| (i, false)).collect::<Vec<_>>();
        appeared_at(&rows(old), &rows(now))
    }

    #[test]
    fn text_before_the_line_is_told_from_a_prompt() {
        let line = "Workers need attention. Run: slc task inbox";
        let rows = [
            "Workers need attention. Run:",
            "│ ❯ Workers need attention. R │",
            "> 초안 Workers need attention.",
            "nothing",
        ]
        .map(String::from);
        assert_eq!(rows_with(&rows, line), [(0, false), (1, false), (2, true)]);
    }

    #[test]
    fn an_earlier_line_that_scrolls_is_not_the_new_one() {
        assert!(!appeared(&[], &[]));
        assert!(appeared(&[], &[20]));
        assert!(!appeared(&[12], &[12]));
        assert!(!appeared(&[12], &[9]), "scrolled by output");
        assert!(!appeared(&[4, 12], &[1, 9]));
        assert!(appeared(&[12], &[9, 20]));
        assert!(appeared(&[2], &[20]), "the old one scrolled away");
    }
}
