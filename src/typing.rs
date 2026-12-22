//! Text put into a session on behalf of the user or of a lead. It goes in as
//! one paste under a hold on the session's input. Enter follows only when it
//! submits that text and nothing else.
//!
//! Every sender keeps the same rules. The process behind the session is the one
//! that was meant, at each step. A session that asks a question gets nothing.
//! Before Enter the text has to show on the screen with nothing in front of it,
//! no draft of the user may be there, and the program must still be an agent, with no
//! shell at its prompt in front. Only
//! a quick command the user chose for a shell runs there. A prompt stands in front
//! of what is typed into a shell, so any output after the text counts as showing it.
mod choose;
mod front;
mod screen;
mod target;

pub use choose::Choose;
use target::candidates;
pub use target::{LIMIT, To, command, deliver};

use crate::{
    sessions,
    tasks::{
        observe::{self, Doing},
        place,
    },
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

/// Why text was not typed, or not submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Gone,
    /// Another process runs under the number of the session.
    Changed,
    Workbench,
    NoAgent,
    NotInFront,
    /// Without a report a permission prompt looks like rest.
    NoReport,
    Waiting,
    InUse,
    Working,
    Draft,
    Held,
    Unreadable,
    NoPaste,
    NotNeeded,
    NotShown,
    Slow,
    AtRest,
    OtherTurn,
    NoStop,
}

impl Why {
    /// For the lead, about a session it does not see.
    pub fn text(self) -> &'static str {
        match self {
            Self::Gone | Self::Changed => "its session is gone",
            Self::Workbench => "a workbench runs in its session",
            Self::NoAgent => "no known agent runs in its session",
            Self::NotInFront => "the agent is not in front in its session",
            Self::NoReport => {
                "its agent does not report what it does, so a permission prompt would look like rest. Set up its hook on the computer (subline-terminal hook)"
            }
            Self::Waiting => "its session waits for a permission or an answer",
            Self::InUse => "a person is using the session",
            Self::Working => "the lead is working",
            Self::Draft => "its input holds unsent text",
            Self::Held => "another program types there",
            Self::Unreadable => "its screen cannot be read",
            Self::NoPaste => "its program takes no pasted text now",
            Self::NotNeeded => "the line is no longer needed",
            Self::NotShown => "its session did not show the line, so it was not sent",
            Self::Slow => "its session was slow, so the line was not sent",
            Self::AtRest => "the agent does not work any more",
            Self::OtherTurn => "the agent was given something else since then",
            Self::NoStop => "slc does not know the key that stops this agent",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    Sent,
    /// Nothing reached the session, or it was taken back before Enter.
    Refused(Why),
    /// The text went in and was not sent, for a reason that holds for a while.
    Unsent(Why),
}

/// Whose session it is.
#[derive(Clone, Copy)]
pub enum Who<'a> {
    /// Its program as launched. An agent queues what is typed while it works.
    Worker(&'a str),
    /// The agent that asked to be woken. Only between two of its turns.
    Lead(&'a str),
    /// Of the user, who sends a line from elsewhere. It may be at work.
    User,
}

/// A daemon ends a hold after three seconds. Then keys of a person go in between,
/// so no key follows later than this, and the first one leaves time for the rest.
const HELD: Duration = Duration::from_millis(2_500);
const START_WITHIN: Duration = Duration::from_secs(1);
/// Counted from the hold, with time left for the last checks.
const SHOWN_BY: Duration = Duration::from_secs(2);
/// How long two keys are apart that a program reads as two.
const KEYS_APART: Duration = Duration::from_millis(50);
const CLEAR_LINE: &[u8] = b"\x15";
const BACKSPACE: u8 = 0x7f;
/// A person who used the session this recently may be about to type.
const JUST_USED_MS: u64 = 3_000;

/// Whether a line may be typed now, or why not.
fn ready(s: &SessionInfo, who: Who<'_>) -> std::result::Result<(), Why> {
    let now = observe::now_ms();
    if !s.permissions.is_empty() {
        return Err(Why::Waiting);
    }
    // The name of its program says nothing of what a wrapper does afterwards.
    if s.pid.is_some_and(front::shell_reads) {
        return Err(Why::NotInFront);
    }
    match who {
        Who::User => {
            // What a session reported outlives its agent, and then a shell
            // would run the line.
            let program = s.program.as_deref().unwrap_or_default();
            let program = program.rsplit('/').next().unwrap_or_default();
            if !activity::agent(program) {
                return Err(Why::NotInFront);
            }
            if !observe::hooked(s) {
                return Err(Why::NoReport);
            }
            match observe::doing(s, program, now).0 {
                Doing::Waiting => Err(Why::Waiting),
                _ => Ok(()),
            }
        }
        Who::Worker(program) => {
            if !activity::agent(program) && !observe::hooked(s) {
                return Err(Why::NoAgent);
            }
            match observe::doing(s, program, now).0 {
                Doing::Waiting => Err(Why::Waiting),
                _ => Ok(()),
            }
        }
        Who::Lead(program) => {
            // Without the agent in front, a shell would run the line. Without a
            // report, a permission prompt looks like rest.
            if s.program.as_deref() != Some(program) || !observe::hooked(s) {
                return Err(Why::NotInFront);
            }
            match observe::doing(s, program, now).0 {
                Doing::Waiting => Err(Why::Waiting),
                Doing::Idle | Doing::Error if now.saturating_sub(s.used_ms) < JUST_USED_MS => {
                    Err(Why::InUse)
                }
                Doing::Idle | Doing::Error => Ok(()),
                _ => Err(Why::Working),
            }
        }
    }
}

/// Type one fixed `line` and Enter. A line that cannot be sent is taken back.
/// `claim` runs last before the first key. Its false leaves the session alone.
pub fn line(
    stream: &mut Stream,
    place: &Place,
    who: Who<'_>,
    line: &str,
    claim: impl FnOnce() -> Result<bool>,
) -> Result<Typed> {
    Typing {
        id: SessionId(place.session),
        text: line,
        enter: true,
        take_back: true,
        shell: false,
        from: None,
    }
    .run(
        stream,
        |stream| {
            let list = sessions::list(stream)?;
            Ok(match place::session(&list, place) {
                Some(session) => ready(session, who),
                None => Err(Why::Gone),
            })
        },
        claim,
    )
}

/// The keys with which a person stops the turn of an agent. A second Esc is
/// what opencode asks for.
fn stop_keys(program: &str) -> Option<&'static [u8]> {
    match program {
        "claude" | "codex" | "gemini" => Some(b"\x1b"),
        "opencode" => Some(b"\x1b\x1b"),
        _ => None,
    }
}

/// Whether slc knows how to stop a turn of this agent.
pub fn stops(program: &str) -> bool {
    stop_keys(program).is_some()
}

/// Press the key that stops the agent's turn, only while it is at work. `same`
/// says whether that turn is still the one that is meant.
pub fn stop(
    stream: &mut Stream,
    place: &Place,
    same: impl Fn(&SessionInfo) -> bool,
) -> Result<Typed> {
    let look = |stream: &mut Stream| {
        let list = sessions::list(stream)?;
        let Some(s) = place::session(&list, place) else {
            return Ok(Err(Why::Gone));
        };
        // At a question the key would be an answer to it.
        if let Err(why) = ready(s, Who::User) {
            return Ok(Err(why));
        }
        let program = s.program.as_deref().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default();
        if observe::doing(s, program, observe::now_ms()).0 != Doing::Busy {
            return Ok(Err(Why::AtRest));
        }
        if !same(s) {
            return Ok(Err(Why::OtherTurn));
        }
        Ok::<_, anyhow::Error>(stop_keys(program).ok_or(Why::NoStop))
    };
    if let Err(why) = look(stream)? {
        return Ok(Typed::Refused(why));
    }
    let typing = Typing {
        id: SessionId(place.session),
        text: "",
        enter: false,
        take_back: false,
        shell: false,
        from: None,
    };
    if !typing.hold(stream)?.0 {
        return Ok(Typed::Refused(Why::Held));
    }
    let pressed = (|| {
        // It may have come to rest before the hold.
        let keys = match look(stream)? {
            Ok(keys) => keys,
            Err(why) => return Ok(Typed::Refused(why)),
        };
        let kitty = observe::peek(stream, typing.id, 1).is_some_and(|s| s.modes.kitty != 0);
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                thread::sleep(KEYS_APART);
            }
            let bytes = match kitty {
                true => b"\x1b[27u".to_vec(),
                false => vec![*key],
            };
            typing.send(stream, bytes, None)?;
        }
        Ok(Typed::Sent)
    })();
    let _ = wire::write(stream, &Request::numbered(typing.id, Act::Release));
    let _ = sessions::list(stream);
    pressed
}

/// `text` as a terminal pastes it. Nothing in it can end the paste.
fn pasted(text: &str, bracketed: bool) -> Vec<u8> {
    let text = plain(text).replace('\n', "\r");
    match bracketed {
        true => format!("\x1b[200~{text}\x1b[201~").into_bytes(),
        false => text.into_bytes(),
    }
}

fn plain(text: &str) -> String {
    let mut text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    text
}

struct Typing<'a> {
    id: SessionId,
    text: &'a str,
    enter: bool,
    /// Text that was not sent goes away again. Only for one line that the
    /// program wrote itself. What a user chose to send stays for the user.
    take_back: bool,
    /// The user means the shell that is there to have the text.
    shell: bool,
    /// The session the text comes from, for the marks between panes.
    from: Option<SessionId>,
}

impl Typing<'_> {
    /// `look` says whether the session may get the text now. It runs before
    /// the hold, under it, and once more before Enter.
    fn run(
        &self,
        stream: &mut Stream,
        look: impl Fn(&mut Stream) -> Result<std::result::Result<(), Why>>,
        claim: impl FnOnce() -> Result<bool>,
    ) -> Result<Typed> {
        if let Err(why) = look(stream)? {
            return Ok(Typed::Refused(why));
        }
        let since = Instant::now();
        match self.hold(stream)? {
            (true, _) => {}
            (false, true) => return Ok(Typed::Refused(Why::Draft)),
            _ => return Ok(Typed::Refused(Why::Held)),
        }
        let typed = self.held(stream, since, look, claim);
        let _ = wire::write(stream, &Request::numbered(self.id, Act::Release));
        // The answer to a list shows that the daemon took all of it. The text
        // may have ended the session, which is no failure to type it.
        let _ = sessions::list(stream);
        typed
    }

    fn held(
        &self,
        stream: &mut Stream,
        since: Instant,
        look: impl Fn(&mut Stream) -> Result<std::result::Result<(), Why>>,
        claim: impl FnOnce() -> Result<bool>,
    ) -> Result<Typed> {
        const ROWS: u16 = 200;
        // A prompt may have come up before the hold.
        if let Err(why) = look(stream)? {
            return Ok(Typed::Refused(why));
        }
        let Some(before) = observe::peek(stream, self.id, ROWS) else {
            return Ok(Typed::Refused(Why::Unreadable));
        };
        // Without this mode a program takes every line break as Enter. A shell
        // may, when the user wants the lines run anyway.
        let bracketed = before.modes.bracketed_paste;
        let lines = plain(self.text).contains('\n');
        if !bracketed && !(self.shell && (self.enter || !lines)) {
            return Ok(Typed::Refused(Why::NoPaste));
        }
        if !claim()? {
            return Ok(Typed::Refused(Why::NotNeeded));
        }
        // The claim may have waited for a store.
        if since.elapsed() >= START_WITHIN {
            return Ok(Typed::Refused(Why::Slow));
        }
        let marks = screen::Marks::new(&plain(self.text));
        let old = marks.find(&before.text());
        let quiet = match self.shell {
            true => self.active(stream)?,
            false => None,
        };
        self.send(stream, pasted(self.text, bracketed), self.from)?;
        if !self.enter {
            return Ok(Typed::Sent);
        }
        let beside_text = loop {
            thread::sleep(KEYS_APART);
            if self.shell {
                // A password prompt shows nothing.
                if self.active(stream)? != quiet {
                    break false;
                }
            } else if let Some(now) = observe::peek(stream, self.id, ROWS)
                && let Some(beside) = marks.find(&now.text()).new_since(&old)
            {
                break beside;
            }
            if since.elapsed() >= SHOWN_BY {
                self.take_back(stream, CLEAR_LINE)?;
                return Ok(Typed::Unsent(Why::NotShown));
            }
        };
        // The daemon forgets a draft when it restarts, and the screen still has it.
        // Only the line itself goes away again.
        if beside_text {
            self.take_back(stream, &vec![BACKSPACE; self.text.chars().count()])?;
            return Ok(Typed::Unsent(Why::Draft));
        }
        // A prompt that came up meanwhile would take the Enter as its answer.
        if let Err(why) = look(stream)? {
            self.take_back(stream, CLEAR_LINE)?;
            return Ok(match self.take_back {
                true => Typed::Refused(why),
                false => Typed::Unsent(why),
            });
        }
        if since.elapsed() >= HELD {
            return Ok(Typed::Unsent(Why::Slow));
        }
        // In a write of its own, or the agent reads it as part of the pasted text.
        self.send(stream, b"\r".to_vec(), None)?;
        thread::sleep(KEYS_APART);
        Ok(Typed::Sent)
    }

    /// When the session last wrote something. None once it is gone.
    fn active(&self, stream: &mut Stream) -> Result<Option<u64>> {
        let list = sessions::list(stream)?;
        Ok(list.iter().find(|s| s.id == self.id).map(|s| s.active_ms))
    }

    fn take_back(&self, stream: &mut Stream, keys: &[u8]) -> Result<()> {
        if self.take_back {
            self.send(stream, keys.to_vec(), None)?;
        }
        Ok(())
    }

    fn send(&self, stream: &mut Stream, bytes: Vec<u8>, from: Option<SessionId>) -> Result<()> {
        let act = Act::Send { bytes, from };
        Ok(wire::write(stream, &Request::numbered(self.id, act))?)
    }

    /// Whether the hold was taken, and whether the user has a draft there. It
    /// ends with the connection, whatever happens.
    fn hold(&self, stream: &mut Stream) -> Result<(bool, bool)> {
        let unless_draft = self.enter;
        let act = Act::Hold { unless_draft };
        wire::write(stream, &Request::numbered(self.id, act))?;
        loop {
            match wire::read(stream)? {
                Some(Notice::Held { taken, draft }) => return Ok((taken, draft)),
                Some(Notice::Error(reason)) => anyhow::bail!(reason),
                None => anyhow::bail!("Disconnected"),
                Some(_) => {}
            }
        }
    }
}
