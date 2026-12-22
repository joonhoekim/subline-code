//! Type a message into a session of the worktree. The text goes in as one
//! paste, and Enter follows only when it submits nothing else.
use crate::{
    ports,
    sessions::{self, Session, clean},
};
use std::{
    io,
    thread::sleep,
    time::{Duration, Instant},
};
use subline_terminal_proto::{
    self as wire, Act, Activity, Notice, Request, SessionId, SessionInfo, Stream, activity::State,
};

/// In bytes. An agent reads a longer list with `slc notes list`.
pub const LIMIT: usize = 128 * 1024;
/// How long two keys are apart that a program reads as two.
const APART: Duration = Duration::from_millis(50);
/// How long to wait for the program to show the pasted text.
const ECHO: Duration = Duration::from_secs(2);
/// The daemon ends a hold after three seconds. Then keys of the user go in
/// between, and an Enter would submit them.
const HELD: Duration = Duration::from_millis(2500);

/// The sessions that can get notes, the likely one first. `shown` are the
/// open terminal tabs with the active one first.
pub fn candidates(sessions: &[Session], shown: &[u64], last: Option<&str>) -> Vec<Session> {
    let mut found = sessions.to_vec();
    found.sort_by_key(|s| {
        let agent = s.agent_program.is_some();
        let tab = shown.iter().position(|id| *id == s.id);
        (
            !agent,
            // Notes usually go back to where the last ones went.
            last != Some(&*s.name),
            s.depth,
            tab.unwrap_or(usize::MAX),
            s.activity.state == Some(State::Error),
        )
    });
    found
}

fn ask<T>(
    socket: &mut Stream,
    request: Request,
    mut answer: impl FnMut(Notice) -> Option<T>,
) -> io::Result<T> {
    wire::write(socket, &request)?;
    loop {
        match wire::read(socket)? {
            Some(Notice::Error(reason)) => return Err(io::Error::other(clean(&reason))),
            None => return Err(io::Error::other("Disconnected")),
            Some(notice) => {
                if let Some(answer) = answer(notice) {
                    return Ok(answer);
                }
            }
        }
    }
}

/// The session the user chose. After a restart of the daemon its number may
/// belong to another one.
pub struct To {
    id: u64,
    name: String,
    identity: Option<String>,
}

impl From<&Session> for To {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id,
            name: s.name.clone(),
            identity: s.identity.clone(),
        }
    }
}

impl To {
    pub fn new(socket: &Stream, s: &SessionInfo) -> Self {
        Self {
            id: s.id.0,
            name: sessions::display_name(s),
            identity: identity(socket, s),
        }
    }

    /// The session as it is now, if it can still get the text.
    fn now(&self, socket: &mut Stream, enter: bool) -> Result<SessionInfo, String> {
        let s = session(socket, self.id)?;
        let name = clean(&s.name);
        let same = match &self.identity {
            Some(_) => identity(socket, &s) == self.identity,
            None => sessions::display_name(&s) == self.name,
        };
        if !same {
            return Err(format!(
                "Another program runs in {name} now. Go back and choose again."
            ));
        }
        if sessions::is_workbench(&s.name, s.program.as_deref()) {
            return Err("Choose a session that is not a workbench".into());
        }
        if enter && sessions::agent_program(&s).is_none() {
            return Err(format!(
                "{name} runs no coding agent, and a shell would run the text as commands. Send without Enter."
            ));
        }
        Ok(s)
    }
}

/// None for a daemon on another machine. Then only the name is known.
fn identity(socket: &Stream, s: &SessionInfo) -> Option<String> {
    let roots = ports::roots(socket, std::slice::from_ref(s));
    roots.get(&s.id.0)?.identity()
}

fn session(socket: &mut Stream, id: u64) -> Result<SessionInfo, String> {
    let list = sessions::list(socket).map_err(|e| clean(&e.to_string()))?;
    list.into_iter()
        .find(|s| s.id == SessionId(id) && s.ended.is_none())
        .ok_or_else(|| "The session has ended. Choose another one.".into())
}

fn waits(s: &SessionInfo) -> bool {
    let told = s.status.as_ref();
    told.is_some_and(|told| told.state == Activity::Waiting)
}

/// The text as a terminal pastes it.
pub fn pasted(text: &str) -> String {
    let mut text = text.replace("\r\n", "\r").replace('\n', "\r");
    text.retain(|c| !c.is_control() || matches!(c, '\r' | '\t'));
    format!("\x1b[200~{text}\x1b[201~")
}

/// Runs away from the input thread. Returns the name of the session. After
/// an error nothing was typed, unless the message says so.
pub fn deliver(to: &To, text: &str, enter: bool) -> Result<String, String> {
    if text.len() > LIMIT {
        return Err(format!(
            "The text is over {} KiB. Choose fewer notes.",
            LIMIT / 1024
        ));
    }
    let error = |e: io::Error| clean(&e.to_string());
    let mut socket = sessions::connect().map_err(error)?;
    let id = to.id;
    let name = clean(&to.now(&mut socket, enter)?.name);
    let act = |act| Request::numbered(SessionId(id), act);
    let screen = ask(
        &mut socket,
        act(Act::Peek { offset: 0, rows: 1 }),
        |n| match n {
            Notice::Peek { screen, .. } => Some(screen),
            _ => None,
        },
    )
    .map_err(error)?
    .ok_or("The session has ended. Choose another one.")?;
    // Without this mode a program takes every line break as Enter.
    if !screen.modes.bracketed_paste {
        return Err(format!(
            "{name} does not accept a paste now. Copy the text instead."
        ));
    }
    // Nothing the user types comes between the text and its Enter. The hold
    // ends with this connection, whatever happens below.
    let since = Instant::now();
    let hold = act(Act::Hold {
        unless_draft: enter,
    });
    let (taken, draft) = ask(&mut socket, hold, |n| match n {
        Notice::Held { taken, draft } => Some((taken, draft)),
        _ => None,
    })
    .map_err(error)?;
    if !taken {
        return Err(if draft {
            format!(
                "{name} has text you typed and did not submit. Submit or clear it, or send without Enter."
            )
        } else {
            format!("Something else is typing into {name}. Try again.")
        });
    }
    // Checked under the hold, so that the paste cannot become the answer to a
    // question that came up meanwhile.
    let before = to.now(&mut socket, enter)?;
    if waits(&before) {
        return Err(format!("{name} is waiting for an answer. Give it first."));
    }
    let typed = |bytes: Vec<u8>, from| act(Act::Send { bytes, from });
    let paste = typed(pasted(text).into_bytes(), wire::env::own_session());
    wire::write(&mut socket, &paste).map_err(error)?;
    let partly = |e: String| format!("{e} The text may be in the input of {name}, not submitted.");
    let mut now = session(&mut socket, id).map_err(partly)?;
    if enter {
        // A program that reads both at once takes Enter as a line of the text.
        let start = Instant::now();
        while now.active_ms == before.active_ms && start.elapsed() < ECHO {
            sleep(Duration::from_millis(10));
            now = session(&mut socket, id).map_err(partly)?;
        }
        if now.active_ms == before.active_ms {
            return Err(partly(format!("{name} did not show the text.")));
        }
        sleep(APART);
        // The agent may have ended meanwhile and left the text to a shell.
        if waits(&to.now(&mut socket, enter).map_err(partly)?) {
            return Err(partly(format!("{name} came to wait for an answer.")));
        }
        if since.elapsed() >= HELD {
            return Err(partly(format!("{name} was too slow.")));
        }
        wire::write(&mut socket, &typed(b"\r".to_vec(), None)).map_err(|e| partly(error(e)))?;
        sleep(APART);
    }
    wire::write(&mut socket, &act(Act::Release)).map_err(error)?;
    // The daemon has read everything once it answers. The text may have ended
    // the session, which is no failure to send it.
    let _ = session(&mut socket, id);
    Ok(name)
}
