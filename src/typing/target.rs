//! Text that the user sends to a session chosen by the user.
use super::{Typed, Typing, Why};
use crate::{
    ports,
    sessions::{self, Session, clean},
    tasks::observe::{self, Doing},
};
use std::cell::Cell;
use subline_terminal_proto::{self as wire, SessionId, SessionInfo, Stream, activity::State};

/// In bytes. An agent reads a longer text by itself, from a file or a command.
const LIMIT: usize = 128 * 1024;

/// The sessions that can get text, the likely one first. `shown` are the
/// open terminal tabs with the active one first.
pub fn candidates(sessions: &[Session], shown: &[u64], last: Option<&str>) -> Vec<Session> {
    let mut found = sessions.to_vec();
    found.sort_by_key(|s| {
        let agent = s.agent_program.is_some();
        let tab = shown.iter().position(|id| *id == s.id);
        (
            !agent,
            // Text usually goes back to where the last one went.
            last != Some(&*s.name),
            s.depth,
            tab.unwrap_or(usize::MAX),
            s.activity.state == Some(State::Error),
        )
    });
    found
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

    /// Whether the session can still get the text.
    fn look(&self, socket: &Stream, list: &[SessionInfo], enter: bool) -> Result<(), Why> {
        let live = |s: &&SessionInfo| s.id == SessionId(self.id) && s.ended.is_none();
        let s = list.iter().find(live).ok_or(Why::Gone)?;
        let same = match &self.identity {
            Some(_) => identity(socket, s) == self.identity,
            None => sessions::display_name(s) == self.name,
        };
        if !same {
            return Err(Why::Changed);
        }
        if sessions::is_workbench(&s.name, s.program.as_deref()) {
            return Err(Why::Workbench);
        }
        if enter && sessions::agent_program(s).is_none() {
            return Err(Why::NoAgent);
        }
        let program = s.program.as_deref().unwrap_or_default();
        match observe::doing(s, program, observe::now_ms()).0 {
            Doing::Waiting => Err(Why::Waiting),
            _ => Ok(()),
        }
    }

    fn explain(&self, why: Why) -> String {
        let name = &self.name;
        match why {
            Why::Gone => "The session has ended. Choose another one.".into(),
            Why::Changed => {
                format!("Another program runs in {name} now. Go back and choose again.")
            }
            Why::Workbench => "Choose a session that is not a workbench".into(),
            Why::NoAgent | Why::NotInFront => format!(
                "{name} runs no coding agent, and a shell would run the text as commands. Send without Enter."
            ),
            Why::Waiting => format!("{name} is waiting for an answer. Give it first."),
            Why::Draft => format!(
                "{name} has text you typed and did not submit. Submit or clear it, or send without Enter."
            ),
            Why::Held => format!("Something else is typing into {name}. Try again."),
            Why::Unreadable => format!("The screen of {name} cannot be read. Try again."),
            Why::NoPaste => {
                format!("{name} does not accept a paste now. Copy the text instead.")
            }
            Why::NotShown => format!("{name} did not show the text."),
            Why::Slow => format!("{name} was too slow."),
            Why::InUse | Why::Working | Why::NotNeeded => format!("{name} is in use. Try again."),
        }
    }
}

/// None for a daemon on another machine. Then only the name is known.
fn identity(socket: &Stream, s: &SessionInfo) -> Option<String> {
    let roots = ports::roots(socket, std::slice::from_ref(s));
    roots.get(&s.id.0)?.identity()
}

/// Paste `text` into the session, followed by Enter if `enter` says so. Runs
/// away from the input thread. Returns the name of the session. After an error
/// nothing was typed, unless the message says so.
pub fn deliver(to: &To, text: &str, enter: bool) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("There is no text to send".into());
    }
    if text.len() > LIMIT {
        return Err(format!(
            "The text is over {} KiB. Choose less of it.",
            LIMIT / 1024
        ));
    }
    let partly = |e: String| {
        let name = &to.name;
        format!("{e} The text may be in the input of {name}, not submitted.")
    };
    let started = Cell::new(false);
    let mut socket = sessions::connect().map_err(|e| clean(&e.to_string()))?;
    let typed = Typing {
        id: SessionId(to.id),
        text,
        enter,
        take_back: false,
        from: wire::env::own_session(),
    }
    .run(
        &mut socket,
        |socket| {
            let list = sessions::list(socket)?;
            Ok(to.look(socket, &list, enter))
        },
        || {
            started.set(true);
            Ok(true)
        },
    );
    match typed {
        Ok(Typed::Sent) => Ok(to.name.clone()),
        Ok(Typed::Refused(why)) => Err(to.explain(why)),
        Ok(Typed::Unsent(why)) => Err(partly(to.explain(why))),
        Err(e) => {
            let e = clean(&format!("{e:#}"));
            Err(if started.get() { partly(e) } else { e })
        }
    }
}
